use crate::{
    facade::{
        META_TOOL_CALL, META_TOOL_SEARCH, McpToolsMode, is_domain_tool, is_registered_tool,
        resolve_domain_call, search_tools, tools_for_mode, translate_batch_execute_arguments,
    },
    state::{ConsoleLevel, SessionPhase, SharedState, WaitReadyOutcome},
    tools::{default_timeout_ms_for_tool, is_immediate_tool},
};
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicU8, AtomicU64, AtomicUsize, Ordering},
        mpsc::Sender,
    },
    time::{Duration, Instant},
};

pub const PARSE_ERROR: i64 = -32700;
pub const INVALID_REQUEST: i64 = -32600;
pub const METHOD_NOT_FOUND: i64 = -32601;
pub const INVALID_PARAMS: i64 = -32602;
pub const INTERNAL_ERROR: i64 = -32603;

pub const SUPPORTED_PROTOCOL_VERSIONS: &[&str] = &["2025-03-26", "2024-11-05"];
pub const DEFAULT_PROTOCOL_VERSION: &str = "2025-03-26";

pub const RESOURCE_SESSION_STATUS: &str = "unbound://session/status";
pub const RESOURCE_SCENE_HIERARCHY: &str = "unbound://scene/hierarchy";
pub const RESOURCE_CONSOLE_LOGS: &str = "unbound://console/logs";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct JsonRpcRequest {
    pub jsonrpc: String,
    #[serde(default)]
    pub id: Option<Value>,
    pub method: String,
    #[serde(default)]
    pub params: Option<Value>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct JsonRpcError {
    pub code: i64,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct JsonRpcResponse {
    pub jsonrpc: String,
    pub id: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<JsonRpcError>,
}

impl JsonRpcResponse {
    pub fn ok(id: Value, result: Value) -> Self {
        Self {
            jsonrpc: "2.0".to_string(),
            id,
            result: Some(result),
            error: None,
        }
    }

    pub fn err(id: Value, code: i64, message: impl Into<String>, data: Option<Value>) -> Self {
        Self {
            jsonrpc: "2.0".to_string(),
            id,
            result: None,
            error: Some(JsonRpcError {
                code,
                message: message.into(),
                data,
            }),
        }
    }
}

#[derive(Clone, Debug)]
pub enum ToolOutput {
    Json(Value),
    Image {
        mime_type: String,
        data_base64: String,
        metadata: Value,
    },
    Error {
        code: String,
        message: String,
        stack_trace: Option<String>,
        phase: String,
        details: Option<Value>,
    },
}

impl ToolOutput {
    pub fn json(value: Value) -> Self {
        Self::Json(value)
    }

    pub fn image_bytes(mime_type: impl Into<String>, bytes: &[u8], metadata: Value) -> Self {
        Self::Image {
            mime_type: mime_type.into(),
            data_base64: base64::engine::general_purpose::STANDARD.encode(bytes),
            metadata,
        }
    }

    pub fn error(code: impl Into<String>, message: impl Into<String>, phase: SessionPhase) -> Self {
        Self::Error {
            code: code.into(),
            message: message.into(),
            stack_trace: None,
            phase: phase.as_str().to_string(),
            details: None,
        }
    }

    pub fn to_mcp_result(&self) -> Value {
        match self {
            Self::Json(value) => {
                let text = serde_json::to_string(value).unwrap_or_else(|_| "null".to_string());
                json!({
                    "content": [{
                        "type": "text",
                        "text": text,
                    }],
                    "isError": false,
                })
            }
            Self::Image {
                mime_type,
                data_base64,
                metadata,
            } => {
                let meta_text =
                    serde_json::to_string(metadata).unwrap_or_else(|_| "{}".to_string());
                json!({
                    "content": [
                        {
                            "type": "image",
                            "mimeType": mime_type,
                            "data": data_base64,
                        },
                        {
                            "type": "text",
                            "text": meta_text,
                        }
                    ],
                    "isError": false,
                })
            }
            Self::Error {
                code,
                message,
                stack_trace,
                phase,
                details,
            } => {
                let mut err_obj = Map::new();
                err_obj.insert("code".to_string(), Value::String(code.clone()));
                err_obj.insert("message".to_string(), Value::String(message.clone()));
                err_obj.insert("phase".to_string(), Value::String(phase.clone()));
                if let Some(trace) = stack_trace {
                    err_obj.insert("stackTrace".to_string(), Value::String(trace.clone()));
                }
                if let Some(extra) = details {
                    err_obj.insert("details".to_string(), extra.clone());
                }
                let text = serde_json::to_string(&Value::Object(err_obj))
                    .unwrap_or_else(|_| "{}".to_string());
                json!({
                    "content": [{
                        "type": "text",
                        "text": text,
                    }],
                    "isError": true,
                })
            }
        }
    }
}

pub const DEFAULT_SESSION_ID: &str = "default";

/// Atomic lifecycle state of a queued main-thread [`McpCommand`].
///
/// Every command starts in [`CommandState::Pending`]. Exactly one transition out of `Pending`
/// can ever succeed:
/// - Main-thread consumer claims execution before the deadline: `Pending -> Claimed`
/// - Client cancellation notification or session close: `Pending -> Cancelled`
/// - Request timeout or consumer observing a passed deadline: `Pending -> Expired`
///
/// Once a command transitions to `Claimed`, execution is in-flight and is never retroactively
/// rolled back or relabeled as cancelled/expired.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandState {
    Pending = 0,
    Claimed = 1,
    Cancelled = 2,
    Expired = 3,
}

impl CommandState {
    fn from_u8(raw: u8) -> Self {
        match raw {
            0 => Self::Pending,
            1 => Self::Claimed,
            2 => Self::Cancelled,
            3 => Self::Expired,
            _ => Self::Expired,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Claimed => "claimed",
            Self::Cancelled => "cancelled",
            Self::Expired => "expired",
        }
    }
}

/// Shared atomic cancellation and deadline state for a queued [`McpCommand`].
#[derive(Debug)]
pub struct CommandControl {
    session_id: String,
    request_id: Value,
    deadline: Instant,
    state: AtomicU8,
}

impl CommandControl {
    pub fn new(session_id: impl Into<String>, request_id: Value, deadline: Instant) -> Self {
        Self {
            session_id: session_id.into(),
            request_id,
            deadline,
            state: AtomicU8::new(CommandState::Pending as u8),
        }
    }

    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    pub fn request_id(&self) -> &Value {
        &self.request_id
    }

    pub fn deadline(&self) -> Instant {
        self.deadline
    }

    pub fn state(&self) -> CommandState {
        CommandState::from_u8(self.state.load(Ordering::Acquire))
    }

    /// Atomically claims this command for execution (`Pending -> Claimed`), failing with
    /// `Err(CommandState::Expired)` if the deadline has already passed or `Err(actual)` if the
    /// command was already cancelled, expired, or claimed.
    pub fn try_claim(&self) -> Result<(), CommandState> {
        self.try_claim_at(Instant::now())
    }

    /// Deterministic variant of [`Self::try_claim`] using an explicit timestamp.
    pub fn try_claim_at(&self, now: Instant) -> Result<(), CommandState> {
        if now >= self.deadline {
            return match self.state.compare_exchange(
                CommandState::Pending as u8,
                CommandState::Expired as u8,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => Err(CommandState::Expired),
                Err(actual) => Err(CommandState::from_u8(actual)),
            };
        }
        match self.state.compare_exchange(
            CommandState::Pending as u8,
            CommandState::Claimed as u8,
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            Ok(_) => Ok(()),
            Err(actual) => Err(CommandState::from_u8(actual)),
        }
    }

    /// Atomically cancels this command (`Pending -> Cancelled`). Returns `Err(actual)` if it was
    /// already claimed (in-flight), cancelled, or expired.
    pub fn try_cancel(&self) -> Result<(), CommandState> {
        match self.state.compare_exchange(
            CommandState::Pending as u8,
            CommandState::Cancelled as u8,
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            Ok(_) => Ok(()),
            Err(actual) => Err(CommandState::from_u8(actual)),
        }
    }

    /// Atomically expires this command (`Pending -> Expired`). Returns `Err(actual)` if it was
    /// already claimed (in-flight), cancelled, or expired.
    pub fn try_expire(&self) -> Result<(), CommandState> {
        match self.state.compare_exchange(
            CommandState::Pending as u8,
            CommandState::Expired as u8,
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            Ok(_) => Ok(()),
            Err(actual) => Err(CommandState::from_u8(actual)),
        }
    }
}

/// Outcome of a cancellation request or session close sweep.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CancelResult {
    /// Commands atomically transitioned `Pending -> Cancelled` before execution started.
    pub cancelled: usize,
    /// Matching commands that had already transitioned to `Claimed` (in-flight) and were NOT
    /// retroactively rolled back.
    pub already_claimed: usize,
}

enum ReplySlot {
    Empty,
    Ready(ToolOutput),
    Cancelled(ToolOutput),
    Disconnected,
}

struct ReplyState {
    slot: Mutex<ReplySlot>,
    cv: Condvar,
    producers: AtomicUsize,
}

impl ReplyState {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            slot: Mutex::new(ReplySlot::Empty),
            cv: Condvar::new(),
            producers: AtomicUsize::new(1),
        })
    }

    fn deliver_cancelled(&self, output: ToolOutput) {
        let mut slot = self.slot.lock().unwrap_or_else(|e| e.into_inner());
        if matches!(*slot, ReplySlot::Empty) {
            *slot = ReplySlot::Cancelled(output);
            self.cv.notify_all();
        }
    }

    fn take_if_ready(&self) -> Option<ToolOutput> {
        let mut slot = self.slot.lock().unwrap_or_else(|e| e.into_inner());
        match std::mem::replace(&mut *slot, ReplySlot::Empty) {
            ReplySlot::Ready(out) | ReplySlot::Cancelled(out) => Some(out),
            other => {
                *slot = other;
                None
            }
        }
    }

    fn wait_until(&self, deadline: Instant) -> ReplyWaitResult {
        let mut slot = self.slot.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            match std::mem::replace(&mut *slot, ReplySlot::Empty) {
                ReplySlot::Ready(out) => return ReplyWaitResult::Output(out),
                ReplySlot::Cancelled(out) => return ReplyWaitResult::Output(out),
                ReplySlot::Disconnected => {
                    *slot = ReplySlot::Disconnected;
                    return ReplyWaitResult::Disconnected;
                }
                ReplySlot::Empty => {}
            }
            let now = Instant::now();
            if now >= deadline {
                return ReplyWaitResult::TimedOut;
            }
            let remaining = deadline.saturating_duration_since(now);
            let (next_slot, wait_res) = self
                .cv
                .wait_timeout(slot, remaining)
                .unwrap_or_else(|e| e.into_inner());
            slot = next_slot;
            if wait_res.timed_out() && matches!(*slot, ReplySlot::Empty) {
                return ReplyWaitResult::TimedOut;
            }
        }
    }
}

enum ReplyWaitResult {
    Output(ToolOutput),
    Disconnected,
    TimedOut,
}

/// Producer handle owned by [`McpCommand`] (and movable/clonable into async pending ops).
///
/// Unlike holding a cloned `SyncSender` in the router's cancellation registry, `Router` only holds
/// a non-producing observer handle (`Arc<ReplyState>`). Dropping the last [`CommandReply`] without
/// calling [`Self::send`] immediately wakes any waiting caller with a `"disconnected"` error
/// instead of hanging until the command timeout.
pub struct CommandReply {
    state: Arc<ReplyState>,
}

impl std::fmt::Debug for CommandReply {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CommandReply").finish_non_exhaustive()
    }
}

impl CommandReply {
    fn new(state: Arc<ReplyState>) -> Self {
        Self { state }
    }

    pub fn send(&self, output: ToolOutput) -> Result<(), ToolOutput> {
        let mut slot = self.state.slot.lock().unwrap_or_else(|e| e.into_inner());
        if matches!(*slot, ReplySlot::Empty) {
            *slot = ReplySlot::Ready(output);
            self.state.cv.notify_all();
            Ok(())
        } else {
            Err(output)
        }
    }
}

impl Clone for CommandReply {
    fn clone(&self) -> Self {
        self.state.producers.fetch_add(1, Ordering::Relaxed);
        Self {
            state: Arc::clone(&self.state),
        }
    }
}

impl Drop for CommandReply {
    fn drop(&mut self) {
        if self.state.producers.fetch_sub(1, Ordering::AcqRel) == 1 {
            let mut slot = self.state.slot.lock().unwrap_or_else(|e| e.into_inner());
            if matches!(*slot, ReplySlot::Empty) {
                *slot = ReplySlot::Disconnected;
                self.state.cv.notify_all();
            }
        }
    }
}

pub struct McpCommand {
    pub tool: String,
    pub arguments: Value,
    pub reply: CommandReply,
    pub control: Arc<CommandControl>,
}

impl McpCommand {
    pub fn session_id(&self) -> &str {
        self.control.session_id()
    }

    pub fn request_id(&self) -> &Value {
        self.control.request_id()
    }

    pub fn deadline(&self) -> Instant {
        self.control.deadline()
    }

    pub fn state(&self) -> CommandState {
        self.control.state()
    }

    /// Atomically claims this command (`Pending -> Claimed`) before invoking any handler.
    pub fn try_claim(&self) -> Result<(), CommandState> {
        self.control.try_claim()
    }

    /// Deterministic variant of [`Self::try_claim`] using an explicit timestamp.
    pub fn try_claim_at(&self, now: Instant) -> Result<(), CommandState> {
        self.control.try_claim_at(now)
    }

    pub fn send_result(self, output: ToolOutput) {
        let _ = self.reply.send(output);
    }
}

struct ActiveCommandEntry {
    seq: u64,
    tool: String,
    control: Arc<CommandControl>,
    reply_state: Arc<ReplyState>,
}

#[derive(Default)]
struct ActiveCommandRegistry {
    entries: HashMap<(String, String), Vec<ActiveCommandEntry>>,
    closed_sessions: HashSet<String>,
}

struct ActiveCommandGuard<'a> {
    router: &'a Router,
    key: (String, String),
    seq: u64,
}

impl Drop for ActiveCommandGuard<'_> {
    fn drop(&mut self) {
        self.router.unregister_active_command(&self.key, self.seq);
    }
}

fn canonical_request_id_key(id: &Value) -> String {
    serde_json::to_string(id).unwrap_or_else(|_| "null".to_string())
}

pub struct Router {
    shared: Arc<SharedState>,
    cmd_tx: Sender<McpCommand>,
    tools_mode: McpToolsMode,
    initialize_seen: AtomicBool,
    initialized: AtomicBool,
    cancelled_notifications: AtomicU64,
    next_command_seq: AtomicU64,
    active_commands: Mutex<ActiveCommandRegistry>,
}

impl Router {
    pub fn new(shared: Arc<SharedState>, cmd_tx: Sender<McpCommand>) -> Self {
        Self::with_tools_mode(shared, cmd_tx, McpToolsMode::Compact)
    }

    pub fn with_tools_mode(
        shared: Arc<SharedState>,
        cmd_tx: Sender<McpCommand>,
        tools_mode: McpToolsMode,
    ) -> Self {
        Self {
            shared,
            cmd_tx,
            tools_mode,
            initialize_seen: AtomicBool::new(false),
            initialized: AtomicBool::new(false),
            cancelled_notifications: AtomicU64::new(0),
            next_command_seq: AtomicU64::new(1),
            active_commands: Mutex::new(ActiveCommandRegistry::default()),
        }
    }

    fn register_active_command(
        &self,
        session_id: &str,
        request_id: &Value,
        tool: &str,
        control: Arc<CommandControl>,
        reply_state: Arc<ReplyState>,
    ) -> Result<ActiveCommandGuard<'_>, ()> {
        let seq = self.next_command_seq.fetch_add(1, Ordering::Relaxed);
        let key = (session_id.to_string(), canonical_request_id_key(request_id));
        let mut active = self
            .active_commands
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if active.closed_sessions.contains(session_id) {
            let _ = control.try_cancel();
            return Err(());
        }
        active
            .entries
            .entry(key.clone())
            .or_default()
            .push(ActiveCommandEntry {
                seq,
                tool: tool.to_string(),
                control,
                reply_state,
            });
        Ok(ActiveCommandGuard {
            router: self,
            key,
            seq,
        })
    }

    fn unregister_active_command(&self, key: &(String, String), seq: u64) {
        let mut active = self
            .active_commands
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(entries) = active.entries.get_mut(key) {
            entries.retain(|entry| entry.seq != seq);
            if entries.is_empty() {
                active.entries.remove(key);
            }
        }
    }

    /// Attempts to cancel all pending commands matching `(session_id, request_id)`.
    ///
    /// Commands still `Pending` are atomically transitioned to `Cancelled` and their blocked
    /// callers are immediately woken with a structured cancellation error. Commands already
    /// `Claimed` (in-flight) are left undisturbed and counted in `already_claimed`.
    pub fn cancel_request(
        &self,
        session_id: &str,
        request_id: &Value,
        reason: Option<&str>,
    ) -> CancelResult {
        let key = (session_id.to_string(), canonical_request_id_key(request_id));
        let candidates: Vec<(String, Arc<CommandControl>, Arc<ReplyState>)> = {
            let active = self
                .active_commands
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            active
                .entries
                .get(&key)
                .map(|entries| {
                    entries
                        .iter()
                        .map(|e| {
                            (
                                e.tool.clone(),
                                Arc::clone(&e.control),
                                Arc::clone(&e.reply_state),
                            )
                        })
                        .collect()
                })
                .unwrap_or_default()
        };
        self.cancel_entries(candidates, reason)
    }

    /// Cancels every still-`Pending` command belonging to `session_id` (e.g. when an HTTP session
    /// is closed via `DELETE /mcp` or a stdio transport reaches EOF) and marks `session_id` closed
    /// so concurrent in-flight dispatch threads for that session cannot enqueue new commands.
    pub fn close_session(&self, session_id: &str) -> CancelResult {
        let candidates: Vec<(String, Arc<CommandControl>, Arc<ReplyState>)> = {
            let mut active = self
                .active_commands
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if session_id != DEFAULT_SESSION_ID {
                active.closed_sessions.insert(session_id.to_string());
            }
            active
                .entries
                .iter()
                .filter(|((sid, _), _)| sid == session_id)
                .flat_map(|(_, entries)| {
                    entries.iter().map(|e| {
                        (
                            e.tool.clone(),
                            Arc::clone(&e.control),
                            Arc::clone(&e.reply_state),
                        )
                    })
                })
                .collect()
        };
        self.cancel_entries(candidates, Some("MCP session closed"))
    }

    /// Cancels every still-`Pending` command across all sessions (used on server shutdown).
    pub fn cancel_all_pending(&self, reason: &str) -> CancelResult {
        let candidates: Vec<(String, Arc<CommandControl>, Arc<ReplyState>)> = {
            let active = self
                .active_commands
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            active
                .entries
                .values()
                .flat_map(|entries| {
                    entries.iter().map(|e| {
                        (
                            e.tool.clone(),
                            Arc::clone(&e.control),
                            Arc::clone(&e.reply_state),
                        )
                    })
                })
                .collect()
        };
        self.cancel_entries(candidates, Some(reason))
    }

    fn cancel_entries(
        &self,
        candidates: Vec<(String, Arc<CommandControl>, Arc<ReplyState>)>,
        reason: Option<&str>,
    ) -> CancelResult {
        let mut outcome = CancelResult::default();
        let phase = self.shared.phase();
        for (tool, control, reply_state) in candidates {
            match control.try_cancel() {
                Ok(()) => {
                    outcome.cancelled += 1;
                    reply_state.deliver_cancelled(cancelled_tool_output(&tool, phase, reason));
                }
                Err(CommandState::Claimed) => {
                    outcome.already_claimed += 1;
                }
                Err(CommandState::Cancelled | CommandState::Expired | CommandState::Pending) => {}
            }
        }
        if outcome.cancelled > 0 {
            self.shared.notify_phase_waiters();
        }
        outcome
    }

    pub fn tools_mode(&self) -> McpToolsMode {
        self.tools_mode
    }

    pub fn shared(&self) -> &Arc<SharedState> {
        &self.shared
    }

    /// Returns `true` once an `initialize` request has been processed.
    pub fn has_initialize_request(&self) -> bool {
        self.initialize_seen.load(Ordering::Acquire)
    }

    /// Returns `true` once the client's `notifications/initialized` notification has been handled.
    pub fn is_initialized(&self) -> bool {
        self.initialized.load(Ordering::Acquire)
    }

    /// Number of `notifications/cancelled` notifications processed by this router.
    pub fn cancelled_notification_count(&self) -> u64 {
        self.cancelled_notifications.load(Ordering::Relaxed)
    }

    /// Parses and dispatches a JSON-RPC 2.0 payload (single object or batch array) under the
    /// default session ID.
    ///
    /// Returns `None` when every message in the payload is a notification.
    pub fn handle_message(&self, raw: &str) -> Option<String> {
        self.handle_message_for_session(DEFAULT_SESSION_ID, raw)
    }

    /// Parses and dispatches a JSON-RPC 2.0 payload scoped to `session_id` so cancellation
    /// notifications and session close only affect requests belonging to that session.
    pub fn handle_message_for_session(&self, session_id: &str, raw: &str) -> Option<String> {
        let value = match serde_json::from_str::<Value>(raw) {
            Ok(v) => v,
            Err(err) => {
                let resp = JsonRpcResponse::err(
                    Value::Null,
                    PARSE_ERROR,
                    format!("Parse error: {err}"),
                    None,
                );
                return serde_json::to_string(&resp).ok();
            }
        };
        let response = self.handle_value_for_session(session_id, value)?;
        serde_json::to_string(&response).ok()
    }

    pub fn handle_value(&self, value: Value) -> Option<Value> {
        self.handle_value_for_session(DEFAULT_SESSION_ID, value)
    }

    pub fn handle_value_for_session(&self, session_id: &str, value: Value) -> Option<Value> {
        match value {
            Value::Array(items) => {
                if items.is_empty() {
                    let resp = JsonRpcResponse::err(
                        Value::Null,
                        INVALID_REQUEST,
                        "Empty JSON-RPC batch",
                        None,
                    );
                    return serde_json::to_value(resp).ok();
                }
                let mut responses = Vec::new();
                for item in items {
                    if let Some(resp) = self.handle_single_value_for_session(session_id, item)
                        && let Ok(val) = serde_json::to_value(resp)
                    {
                        responses.push(val);
                    }
                }
                if responses.is_empty() {
                    None
                } else {
                    Some(Value::Array(responses))
                }
            }
            other => self
                .handle_single_value_for_session(session_id, other)
                .and_then(|resp| serde_json::to_value(resp).ok()),
        }
    }

    fn handle_single_value_for_session(
        &self,
        session_id: &str,
        value: Value,
    ) -> Option<JsonRpcResponse> {
        let has_id_member = value.as_object().is_some_and(|obj| obj.contains_key("id"));
        let fallback_id = value.get("id").cloned().unwrap_or(Value::Null);
        let mut req = match serde_json::from_value::<JsonRpcRequest>(value) {
            Ok(req) => req,
            Err(err) => {
                return Some(JsonRpcResponse::err(
                    fallback_id,
                    INVALID_REQUEST,
                    format!("Invalid JSON-RPC request: {err}"),
                    None,
                ));
            }
        };
        // Distinguish JSON-RPC notifications (absent `id` member) from requests with explicit
        // `"id": null`, which serde otherwise collapses into `Option::None`.
        if has_id_member && req.id.is_none() {
            req.id = Some(Value::Null);
        }
        self.handle_request_for_session(session_id, req)
    }

    pub fn handle_request(&self, req: JsonRpcRequest) -> Option<JsonRpcResponse> {
        self.handle_request_for_session(DEFAULT_SESSION_ID, req)
    }

    pub fn handle_request_for_session(
        &self,
        session_id: &str,
        req: JsonRpcRequest,
    ) -> Option<JsonRpcResponse> {
        if req.jsonrpc != "2.0" {
            return Some(JsonRpcResponse::err(
                req.id.unwrap_or(Value::Null),
                INVALID_REQUEST,
                format!("Unsupported jsonrpc version '{}'", req.jsonrpc),
                None,
            ));
        }

        // JSON-RPC 2.0 notifications omit `id`: dispatch their side effects before requiring
        // `id`, and return `None` so no JSON-RPC response body is emitted (HTTP returns 202).
        let Some(id) = req.id else {
            self.handle_notification(session_id, &req.method, req.params);
            return None;
        };

        match req.method.as_str() {
            "initialize" => Some(self.handle_initialize(id, req.params)),
            "notifications/initialized" => {
                self.handle_notification(session_id, "notifications/initialized", req.params);
                Some(JsonRpcResponse::ok(id, json!({})))
            }
            "ping" => Some(JsonRpcResponse::ok(id, json!({}))),
            "tools/list" => Some(JsonRpcResponse::ok(
                id,
                json!({ "tools": tools_for_mode(self.tools_mode) }),
            )),
            "tools/call" => Some(self.handle_tools_call(session_id, id, req.params)),
            "resources/list" => Some(self.handle_resources_list(id)),
            "resources/read" => Some(self.handle_resources_read(session_id, id, req.params)),
            other => Some(JsonRpcResponse::err(
                id,
                METHOD_NOT_FOUND,
                format!("Method not found: {other}"),
                None,
            )),
        }
    }

    fn handle_notification(&self, session_id: &str, method: &str, params: Option<Value>) {
        match method {
            "notifications/initialized" => {
                self.initialized.store(true, Ordering::Release);
                tracing::debug!("MCP session transitioned to initialized");
            }
            "notifications/cancelled" => {
                let request_id = params.as_ref().and_then(|p| p.get("requestId"));
                let reason = params
                    .as_ref()
                    .and_then(|p| p.get("reason"))
                    .and_then(Value::as_str);
                self.cancelled_notifications.fetch_add(1, Ordering::Relaxed);
                if let Some(req_id) = request_id {
                    let outcome = self.cancel_request(session_id, req_id, reason);
                    tracing::debug!(
                        session_id,
                        ?request_id,
                        ?reason,
                        cancelled = outcome.cancelled,
                        already_claimed = outcome.already_claimed,
                        "MCP client sent notifications/cancelled"
                    );
                } else {
                    tracing::debug!(
                        session_id,
                        ?reason,
                        "MCP client sent notifications/cancelled without requestId"
                    );
                }
            }
            other => {
                tracing::trace!("Ignoring unhandled JSON-RPC notification '{other}'");
            }
        }
    }

    fn handle_initialize(&self, id: Value, params: Option<Value>) -> JsonRpcResponse {
        self.initialize_seen.store(true, Ordering::Release);
        let requested = params
            .as_ref()
            .and_then(|p| p.get("protocolVersion"))
            .and_then(Value::as_str);
        let protocol_version = match requested {
            Some(v) if SUPPORTED_PROTOCOL_VERSIONS.contains(&v) => v,
            _ => DEFAULT_PROTOCOL_VERSION,
        };
        JsonRpcResponse::ok(
            id,
            json!({
                "protocolVersion": protocol_version,
                "capabilities": {
                    "tools": { "listChanged": false },
                    "resources": { "listChanged": false }
                },
                "serverInfo": {
                    "name": "unbound-edit",
                    "version": env!("CARGO_PKG_VERSION")
                }
            }),
        )
    }

    fn handle_tools_call(
        &self,
        session_id: &str,
        id: Value,
        params: Option<Value>,
    ) -> JsonRpcResponse {
        let Some(params_obj) = params.as_ref().and_then(Value::as_object) else {
            return JsonRpcResponse::err(
                id,
                INVALID_PARAMS,
                "tools/call requires an object params payload",
                None,
            );
        };

        let Some(name) = params_obj.get("name").and_then(Value::as_str) else {
            return JsonRpcResponse::err(
                id,
                INVALID_PARAMS,
                "tools/call requires string 'name'",
                None,
            );
        };

        if !is_registered_tool(name) {
            return JsonRpcResponse::err(id, INVALID_PARAMS, format!("Unknown tool: {name}"), None);
        }

        let arguments = params_obj
            .get("arguments")
            .cloned()
            .unwrap_or_else(|| json!({}));

        let output = self.dispatch_tool(session_id, &id, name, arguments);

        JsonRpcResponse::ok(id, output.to_mcp_result())
    }

    fn dispatch_tool(
        &self,
        session_id: &str,
        request_id: &Value,
        name: &str,
        arguments: Value,
    ) -> ToolOutput {
        if name == META_TOOL_SEARCH {
            return match search_tools(&arguments) {
                Ok(v) => ToolOutput::Json(v),
                Err(msg) => ToolOutput::error("invalid_argument", msg, self.shared.phase()),
            };
        }
        if name == META_TOOL_CALL {
            return self.dispatch_meta_tool_call(session_id, request_id, arguments);
        }
        self.dispatch_resolved_tool(session_id, request_id, name, arguments)
    }

    fn dispatch_meta_tool_call(
        &self,
        session_id: &str,
        request_id: &Value,
        arguments: Value,
    ) -> ToolOutput {
        let phase = self.shared.phase();
        let Some(obj) = arguments.as_object() else {
            return ToolOutput::error(
                "invalid_argument",
                "tool_call requires a JSON object arguments payload",
                phase,
            );
        };

        let unexpected: Vec<&str> = obj
            .keys()
            .map(String::as_str)
            .filter(|k| !matches!(*k, "name" | "arguments"))
            .collect();
        if !unexpected.is_empty() {
            return ToolOutput::error(
                "invalid_argument",
                format!(
                    "Unknown parameter(s) [{}] for 'tool_call'; pass target tool parameters inside 'arguments'.",
                    unexpected.join(", ")
                ),
                phase,
            );
        }

        let Some(target_name) = obj
            .get("name")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        else {
            return ToolOutput::error(
                "invalid_argument",
                "tool_call requires a non-empty string 'name'",
                phase,
            );
        };

        if target_name == META_TOOL_CALL {
            return ToolOutput::error(
                "recursive_tool_call",
                "Recursive 'tool_call' invocations are not allowed.",
                phase,
            );
        }

        if !is_registered_tool(target_name) {
            return ToolOutput::error(
                "unknown_tool",
                format!(
                    "Unknown tool: {target_name}. Use 'tool_search' to discover available tools."
                ),
                phase,
            );
        }

        let target_args = match obj.get("arguments") {
            None | Some(Value::Null) => json!({}),
            Some(Value::Object(map)) => Value::Object(map.clone()),
            Some(_) => {
                return ToolOutput::error(
                    "invalid_argument",
                    "Parameter 'arguments' for 'tool_call' must be a JSON object.",
                    phase,
                );
            }
        };

        if target_name == META_TOOL_SEARCH {
            return match search_tools(&target_args) {
                Ok(v) => ToolOutput::Json(v),
                Err(msg) => ToolOutput::error("invalid_argument", msg, self.shared.phase()),
            };
        }

        self.dispatch_resolved_tool(session_id, request_id, target_name, target_args)
    }

    fn dispatch_resolved_tool(
        &self,
        session_id: &str,
        request_id: &Value,
        name: &str,
        arguments: Value,
    ) -> ToolOutput {
        let (resolved_name, resolved_args) = if is_domain_tool(name) {
            match resolve_domain_call(name, arguments) {
                Ok((target, forwarded)) => (target, forwarded),
                Err(msg) => {
                    return ToolOutput::error("invalid_argument", msg, self.shared.phase());
                }
            }
        } else {
            (name, arguments)
        };

        if resolved_name == "batch_execute" {
            let translated = match translate_batch_execute_arguments(resolved_args) {
                Ok(v) => v,
                Err(err) => {
                    return ToolOutput::Error {
                        code: err.code.to_string(),
                        message: err.message,
                        stack_trace: None,
                        phase: self.shared.phase().as_str().to_string(),
                        details: Some(json!({ "index": err.index, "tool": err.tool })),
                    };
                }
            };
            return self.dispatch_main_thread_tool(
                session_id,
                request_id,
                "batch_execute",
                translated,
            );
        }

        if is_immediate_tool(resolved_name) {
            self.dispatch_immediate_tool(resolved_name, &resolved_args)
        } else {
            self.dispatch_main_thread_tool(session_id, request_id, resolved_name, resolved_args)
        }
    }

    fn dispatch_immediate_tool(&self, name: &str, arguments: &Value) -> ToolOutput {
        match name {
            "session_status" => {
                let snapshot = self.shared.snapshot();
                match serde_json::to_value(snapshot) {
                    Ok(v) => ToolOutput::Json(v),
                    Err(err) => ToolOutput::error(
                        "serialization_error",
                        format!("Failed to serialize status snapshot: {err}"),
                        self.shared.phase(),
                    ),
                }
            }
            "console_read" => self.handle_console_read(arguments),
            "console_clear" => {
                let cleared = self.shared.console_clear();
                ToolOutput::Json(json!({ "cleared": cleared }))
            }
            _ => ToolOutput::error(
                "unknown_tool",
                format!("Unhandled immediate tool: {name}"),
                self.shared.phase(),
            ),
        }
    }

    fn handle_console_read(&self, arguments: &Value) -> ToolOutput {
        let levels = match parse_levels_arg(arguments.get("levels")) {
            Ok(levels) => levels,
            Err(msg) => {
                return ToolOutput::error("invalid_argument", msg, self.shared.phase());
            }
        };

        let search = arguments.get("search").and_then(Value::as_str);
        let use_regex = arguments
            .get("regex")
            .or_else(|| arguments.get("useRegex"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let offset = arguments.get("offset").and_then(Value::as_u64).unwrap_or(0) as usize;
        let limit = arguments
            .get("limit")
            .and_then(Value::as_u64)
            .unwrap_or(200) as usize;

        match self
            .shared
            .console_read(levels.as_deref(), search, use_regex, offset, limit)
        {
            Ok(result) => match serde_json::to_value(result) {
                Ok(v) => ToolOutput::Json(v),
                Err(err) => ToolOutput::error(
                    "serialization_error",
                    format!("Failed to serialize console result: {err}"),
                    self.shared.phase(),
                ),
            },
            Err(err) => ToolOutput::error("invalid_regex", err, self.shared.phase()),
        }
    }

    fn dispatch_main_thread_tool(
        &self,
        session_id: &str,
        request_id: &Value,
        name: &str,
        arguments: Value,
    ) -> ToolOutput {
        let wait = arguments
            .get("wait")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let env_timeout_ms = std::env::var("UNBOUND_MCP_TIMEOUT_MS")
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .filter(|&ms| ms > 0);
        let timeout_ms = resolve_tool_timeout_ms(name, &arguments, env_timeout_ms);
        let total_timeout = Duration::from_millis(timeout_ms);
        let started = Instant::now();
        let deadline = started + total_timeout;

        let current_phase = self.shared.phase();
        if current_phase == SessionPhase::ShuttingDown || self.shared.is_shutdown_requested() {
            return ToolOutput::error(
                "shutting_down",
                "Session is shutting down",
                SessionPhase::ShuttingDown,
            );
        }

        let reply_state = ReplyState::new();
        let control = Arc::new(CommandControl::new(
            session_id,
            request_id.clone(),
            deadline,
        ));
        let Ok(_active_guard) = self.register_active_command(
            session_id,
            request_id,
            name,
            Arc::clone(&control),
            Arc::clone(&reply_state),
        ) else {
            return cancelled_tool_output(name, current_phase, Some("MCP session closed"));
        };

        if current_phase.is_busy() {
            if !wait {
                return ToolOutput::error(
                    "busy",
                    format!("Session is busy in phase '{}'", current_phase.as_str()),
                    current_phase,
                );
            }
            match self
                .shared
                .wait_until_ready_or(deadline, || control.state() == CommandState::Cancelled)
            {
                WaitReadyOutcome::Ready(SessionPhase::ShuttingDown) => {
                    return ToolOutput::error(
                        "shutting_down",
                        "Session shut down while waiting for busy phase to complete",
                        SessionPhase::ShuttingDown,
                    );
                }
                WaitReadyOutcome::Ready(_) => {}
                WaitReadyOutcome::Aborted => {
                    if let Some(output) = reply_state.take_if_ready() {
                        return output;
                    }
                    return cancelled_tool_output(name, self.shared.phase(), None);
                }
                WaitReadyOutcome::TimedOut(busy_phase) => {
                    if let Err(CommandState::Cancelled) = control.try_expire() {
                        if let Some(output) = reply_state.take_if_ready() {
                            return output;
                        }
                        return cancelled_tool_output(name, busy_phase, None);
                    }
                    return ToolOutput::Error {
                        code: "timeout".to_string(),
                        message: format!(
                            "Timed out after {}ms waiting for phase '{}' to complete",
                            timeout_ms,
                            busy_phase.as_str()
                        ),
                        stack_trace: None,
                        phase: busy_phase.as_str().to_string(),
                        details: Some(json!({
                            "state": "expired",
                            "executed": false,
                            "inFlight": false,
                        })),
                    };
                }
            }
        }

        // If cancelled while waiting for a busy phase, do not enqueue the command at all.
        if control.state() == CommandState::Cancelled {
            if let Some(output) = reply_state.take_if_ready() {
                return output;
            }
            return cancelled_tool_output(name, self.shared.phase(), None);
        }

        if Instant::now() >= deadline {
            if let Err(CommandState::Cancelled) = control.try_expire() {
                if let Some(output) = reply_state.take_if_ready() {
                    return output;
                }
                return cancelled_tool_output(name, self.shared.phase(), None);
            }
            return expired_timeout_output(name, timeout_ms, self.shared.phase());
        }

        let cmd = McpCommand {
            tool: name.to_string(),
            arguments,
            reply: CommandReply::new(Arc::clone(&reply_state)),
            control: Arc::clone(&control),
        };

        if self.cmd_tx.send(cmd).is_err() {
            return ToolOutput::error(
                "disconnected",
                "Main thread command queue is closed",
                self.shared.phase(),
            );
        }

        match reply_state.wait_until(deadline) {
            ReplyWaitResult::Output(output) => output,
            ReplyWaitResult::TimedOut => {
                // Handle simultaneous completion or cancellation at the timeout boundary.
                if let Some(output) = reply_state.take_if_ready() {
                    return output;
                }
                match control.try_expire() {
                    Ok(()) | Err(CommandState::Expired) => {
                        expired_timeout_output(name, timeout_ms, self.shared.phase())
                    }
                    Err(CommandState::Claimed) => {
                        if let Some(output) = reply_state.take_if_ready() {
                            return output;
                        }
                        // Execution already started on the main thread; do NOT pretend to roll it
                        // back retroactively — report the in-flight/uncertain state cleanly.
                        ToolOutput::Error {
                            code: "timeout".to_string(),
                            message: format!(
                                "Timed out after {timeout_ms}ms while tool '{name}' was already in-flight; outcome is uncertain and was not rolled back"
                            ),
                            stack_trace: None,
                            phase: self.shared.phase().as_str().to_string(),
                            details: Some(json!({
                                "state": "in_flight",
                                "inFlight": true,
                                "outcomeUncertain": true,
                            })),
                        }
                    }
                    Err(CommandState::Cancelled) => {
                        if let Some(output) = reply_state.take_if_ready() {
                            return output;
                        }
                        cancelled_tool_output(name, self.shared.phase(), None)
                    }
                    Err(CommandState::Pending) => {
                        expired_timeout_output(name, timeout_ms, self.shared.phase())
                    }
                }
            }
            ReplyWaitResult::Disconnected => match control.state() {
                CommandState::Cancelled => {
                    if let Some(output) = reply_state.take_if_ready() {
                        return output;
                    }
                    cancelled_tool_output(name, self.shared.phase(), None)
                }
                CommandState::Expired => {
                    expired_timeout_output(name, timeout_ms, self.shared.phase())
                }
                _ => ToolOutput::error(
                    "disconnected",
                    format!("Tool '{name}' command was dropped before sending a result"),
                    self.shared.phase(),
                ),
            },
        }
    }

    fn handle_resources_list(&self, id: Value) -> JsonRpcResponse {
        JsonRpcResponse::ok(
            id,
            json!({
                "resources": [
                    {
                        "uri": RESOURCE_SESSION_STATUS,
                        "name": "Session Status",
                        "description": "Current Unbound edit session phase, compilation diagnostics, console counts, and open scenes.",
                        "mimeType": "application/json"
                    },
                    {
                        "uri": RESOURCE_SCENE_HIERARCHY,
                        "name": "Scene Hierarchy",
                        "description": "Current GameObject hierarchy across loaded scenes.",
                        "mimeType": "application/json"
                    },
                    {
                        "uri": RESOURCE_CONSOLE_LOGS,
                        "name": "Console Logs",
                        "description": "Recent buffered Unity console log entries.",
                        "mimeType": "application/json"
                    }
                ]
            }),
        )
    }

    fn handle_resources_read(
        &self,
        session_id: &str,
        id: Value,
        params: Option<Value>,
    ) -> JsonRpcResponse {
        let Some(uri) = params
            .as_ref()
            .and_then(|p| p.get("uri"))
            .and_then(Value::as_str)
        else {
            return JsonRpcResponse::err(
                id,
                INVALID_PARAMS,
                "resources/read requires string 'uri'",
                None,
            );
        };

        match uri {
            RESOURCE_SESSION_STATUS => {
                let text = serde_json::to_string(&self.shared.snapshot())
                    .unwrap_or_else(|_| "{}".to_string());
                JsonRpcResponse::ok(
                    id,
                    json!({
                        "contents": [{
                            "uri": uri,
                            "mimeType": "application/json",
                            "text": text
                        }]
                    }),
                )
            }
            RESOURCE_CONSOLE_LOGS => {
                let logs = self
                    .shared
                    .console_read(None, None, false, 0, 500)
                    .unwrap_or_default();
                let text = serde_json::to_string(&logs).unwrap_or_else(|_| "{}".to_string());
                JsonRpcResponse::ok(
                    id,
                    json!({
                        "contents": [{
                            "uri": uri,
                            "mimeType": "application/json",
                            "text": text
                        }]
                    }),
                )
            }
            RESOURCE_SCENE_HIERARCHY => {
                match self.dispatch_main_thread_tool(session_id, &id, "scene_hierarchy", json!({}))
                {
                    ToolOutput::Json(val) => {
                        let text = serde_json::to_string(&val).unwrap_or_else(|_| "{}".to_string());
                        JsonRpcResponse::ok(
                            id,
                            json!({
                                "contents": [{
                                    "uri": uri,
                                    "mimeType": "application/json",
                                    "text": text
                                }]
                            }),
                        )
                    }
                    ToolOutput::Error {
                        code,
                        message,
                        phase,
                        details,
                        ..
                    } => JsonRpcResponse::err(
                        id,
                        INTERNAL_ERROR,
                        message,
                        Some(json!({ "code": code, "phase": phase, "details": details })),
                    ),
                    ToolOutput::Image { metadata, .. } => {
                        let text =
                            serde_json::to_string(&metadata).unwrap_or_else(|_| "{}".to_string());
                        JsonRpcResponse::ok(
                            id,
                            json!({
                                "contents": [{
                                    "uri": uri,
                                    "mimeType": "application/json",
                                    "text": text
                                }]
                            }),
                        )
                    }
                }
            }
            _ => JsonRpcResponse::err(
                id,
                INVALID_PARAMS,
                format!("Unknown resource URI: {uri}"),
                None,
            ),
        }
    }
}

fn cancelled_tool_output(name: &str, phase: SessionPhase, reason: Option<&str>) -> ToolOutput {
    let message = match reason.map(str::trim).filter(|r| !r.is_empty()) {
        Some(r) => format!("Tool '{name}' was cancelled before execution: {r}"),
        None => format!("Tool '{name}' was cancelled before execution"),
    };
    let mut details = Map::new();
    details.insert("state".to_string(), Value::String("cancelled".to_string()));
    details.insert("executed".to_string(), Value::Bool(false));
    details.insert("inFlight".to_string(), Value::Bool(false));
    if let Some(r) = reason.map(str::trim).filter(|r| !r.is_empty()) {
        details.insert("reason".to_string(), Value::String(r.to_string()));
    }
    ToolOutput::Error {
        code: "cancelled".to_string(),
        message,
        stack_trace: None,
        phase: phase.as_str().to_string(),
        details: Some(Value::Object(details)),
    }
}

fn expired_timeout_output(name: &str, timeout_ms: u64, phase: SessionPhase) -> ToolOutput {
    ToolOutput::Error {
        code: "timeout".to_string(),
        message: format!("Timed out after {timeout_ms}ms before tool '{name}' started executing"),
        stack_trace: None,
        phase: phase.as_str().to_string(),
        details: Some(json!({
            "state": "expired",
            "executed": false,
            "inFlight": false,
        })),
    }
}

fn parse_levels_arg(val: Option<&Value>) -> Result<Option<Vec<ConsoleLevel>>, String> {
    let Some(val) = val else {
        return Ok(None);
    };
    if val.is_null() {
        return Ok(None);
    }
    if let Some(arr) = val.as_array() {
        let mut out = Vec::with_capacity(arr.len());
        for item in arr {
            let Some(s) = item.as_str() else {
                return Err("levels entries must be strings".to_string());
            };
            let level =
                ConsoleLevel::parse(s).ok_or_else(|| format!("invalid console level '{s}'"))?;
            out.push(level);
        }
        return Ok(Some(out));
    }
    if let Some(s) = val.as_str() {
        let mut out = Vec::new();
        for part in s.split(',').filter(|p| !p.trim().is_empty()) {
            let level = ConsoleLevel::parse(part)
                .ok_or_else(|| format!("invalid console level '{part}'"))?;
            out.push(level);
        }
        return Ok(Some(out));
    }
    Err("'levels' must be an array of level names".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::mpsc, thread};

    fn test_router() -> (Arc<SharedState>, Arc<Router>, mpsc::Receiver<McpCommand>) {
        let shared = Arc::new(SharedState::new());
        let (tx, rx) = mpsc::channel();
        let router = Arc::new(Router::new(Arc::clone(&shared), tx));
        (shared, router, rx)
    }

    #[test]
    fn initialize_ping_and_notification_handling() {
        let (_shared, router, _rx) = test_router();
        assert!(!router.has_initialize_request());
        assert!(!router.is_initialized());

        let init = router
            .handle_message(
                r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05"}}"#,
            )
            .unwrap();
        let init_val: Value = serde_json::from_str(&init).unwrap();
        assert_eq!(init_val["result"]["protocolVersion"], "2024-11-05");
        assert_eq!(init_val["result"]["serverInfo"]["name"], "unbound-edit");
        assert!(router.has_initialize_request());
        assert!(
            !router.is_initialized(),
            "initialize alone must not mark server initialized before notifications/initialized"
        );

        let notif =
            router.handle_message(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#);
        assert!(notif.is_none());
        assert!(
            router.is_initialized(),
            "notifications/initialized without id must transition router to initialized"
        );

        let cancelled = router.handle_message(
            r#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":99,"reason":"user abort"}}"#,
        );
        assert!(cancelled.is_none());
        assert_eq!(router.cancelled_notification_count(), 1);

        // Unknown notification without id must produce no response (never METHOD_NOT_FOUND).
        assert!(
            router
                .handle_message(r#"{"jsonrpc":"2.0","method":"notifications/unknown"}"#)
                .is_none()
        );

        // Explicit `"id": null` is a request, not a notification.
        let null_id_ping = router
            .handle_message(r#"{"jsonrpc":"2.0","id":null,"method":"ping"}"#)
            .unwrap();
        let null_id_val: Value = serde_json::from_str(&null_id_ping).unwrap();
        assert_eq!(null_id_val["id"], Value::Null);
        assert_eq!(null_id_val["result"], json!({}));

        // Wrong jsonrpc version MUST return INVALID_REQUEST both with and without `id`.
        let bad_ver_with_id = router
            .handle_message(r#"{"jsonrpc":"1.0","id":7,"method":"ping"}"#)
            .unwrap();
        let bad_ver_with_id_val: Value = serde_json::from_str(&bad_ver_with_id).unwrap();
        assert_eq!(bad_ver_with_id_val["id"], 7);
        assert_eq!(bad_ver_with_id_val["error"]["code"], INVALID_REQUEST);

        let bad_ver_no_id = router
            .handle_message(r#"{"jsonrpc":"1.0","method":"ping"}"#)
            .unwrap();
        let bad_ver_no_id_val: Value = serde_json::from_str(&bad_ver_no_id).unwrap();
        assert_eq!(bad_ver_no_id_val["id"], Value::Null);
        assert_eq!(bad_ver_no_id_val["error"]["code"], INVALID_REQUEST);

        let ping = router
            .handle_message(r#"{"jsonrpc":"2.0","id":"p1","method":"ping"}"#)
            .unwrap();
        let ping_val: Value = serde_json::from_str(&ping).unwrap();
        assert_eq!(ping_val["id"], "p1");
        assert_eq!(ping_val["result"], json!({}));
    }

    #[test]
    fn batch_notifications_dispatch_side_effects_without_response() {
        let (_shared, router, _rx) = test_router();
        assert!(!router.is_initialized());

        // Batch containing only notifications returns None while applying state transitions.
        let resp = router.handle_message(
            r#"[{"jsonrpc":"2.0","method":"notifications/initialized"},{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":5}}]"#,
        );
        assert!(resp.is_none());
        assert!(router.is_initialized());
        assert_eq!(router.cancelled_notification_count(), 1);
    }

    #[test]
    fn immediate_tools_work_even_during_busy_phase() {
        let (shared, router, _rx) = test_router();
        shared.set_phase(SessionPhase::Compiling);
        shared.push_log(3, "hello world");
        shared.push_log(0, "bad error");

        let status_raw = router
            .handle_message(
                r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"session_status"}}"#,
            )
            .unwrap();
        let status_val: Value = serde_json::from_str(&status_raw).unwrap();
        assert_eq!(status_val["result"]["isError"], false);
        let payload: Value =
            serde_json::from_str(status_val["result"]["content"][0]["text"].as_str().unwrap())
                .unwrap();
        assert_eq!(payload["phase"], "compiling");
        assert_eq!(payload["console"]["total"], 2);
        assert_eq!(payload["console"]["errors"], 1);

        let read_raw = router
            .handle_message(
                r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"console_read","arguments":{"levels":["error"]}}}"#,
            )
            .unwrap();
        let read_val: Value = serde_json::from_str(&read_raw).unwrap();
        let read_payload: Value =
            serde_json::from_str(read_val["result"]["content"][0]["text"].as_str().unwrap())
                .unwrap();
        assert_eq!(read_payload["filtered"], 1);
        assert_eq!(read_payload["entries"][0]["message"], "bad error");

        let clear_raw = router
            .handle_message(
                r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"console_clear"}}"#,
            )
            .unwrap();
        let clear_val: Value = serde_json::from_str(&clear_raw).unwrap();
        let clear_payload: Value =
            serde_json::from_str(clear_val["result"]["content"][0]["text"].as_str().unwrap())
                .unwrap();
        assert_eq!(clear_payload["cleared"], 2);
    }

    #[test]
    fn main_thread_tool_respects_wait_false_and_dispatches_in_order() {
        let (shared, router, rx) = test_router();
        shared.set_phase(SessionPhase::Compiling);

        let busy_raw = router
            .handle_message(
                r#"{"jsonrpc":"2.0","id":10,"method":"tools/call","params":{"name":"scene_hierarchy","arguments":{"wait":false}}}"#,
            )
            .unwrap();
        let busy_val: Value = serde_json::from_str(&busy_raw).unwrap();
        assert_eq!(busy_val["result"]["isError"], true);
        let err_payload: Value =
            serde_json::from_str(busy_val["result"]["content"][0]["text"].as_str().unwrap())
                .unwrap();
        assert_eq!(err_payload["code"], "busy");
        assert_eq!(err_payload["phase"], "compiling");

        shared.set_phase(SessionPhase::Edit);

        let worker = thread::spawn(move || {
            let cmd = rx.recv().unwrap();
            assert_eq!(cmd.tool, "screenshot");
            cmd.send_result(ToolOutput::image_bytes(
                "image/png",
                b"pngbytes",
                json!({ "width": 640, "height": 480 }),
            ));
        });

        let shot_raw = router
            .handle_message(
                r#"{"jsonrpc":"2.0","id":11,"method":"tools/call","params":{"name":"screenshot","arguments":{"format":"png"}}}"#,
            )
            .unwrap();
        worker.join().unwrap();

        let shot_val: Value = serde_json::from_str(&shot_raw).unwrap();
        assert_eq!(shot_val["result"]["isError"], false);
        assert_eq!(shot_val["result"]["content"][0]["type"], "image");
        assert_eq!(shot_val["result"]["content"][0]["mimeType"], "image/png");
        assert_eq!(shot_val["result"]["content"][0]["data"], "cG5nYnl0ZXM=");
        assert_eq!(shot_val["result"]["content"][1]["type"], "text");
    }

    #[test]
    fn resources_list_and_read() {
        let (shared, router, rx) = test_router();
        shared.set_phase(SessionPhase::Edit);

        let list_raw = router
            .handle_message(r#"{"jsonrpc":"2.0","id":20,"method":"resources/list"}"#)
            .unwrap();
        let list_val: Value = serde_json::from_str(&list_raw).unwrap();
        assert_eq!(list_val["result"]["resources"].as_array().unwrap().len(), 3);

        let status_raw = router
            .handle_message(
                r#"{"jsonrpc":"2.0","id":21,"method":"resources/read","params":{"uri":"unbound://session/status"}}"#,
            )
            .unwrap();
        let status_val: Value = serde_json::from_str(&status_raw).unwrap();
        assert_eq!(
            status_val["result"]["contents"][0]["uri"],
            "unbound://session/status"
        );

        let worker = thread::spawn(move || {
            let cmd = rx.recv().unwrap();
            assert_eq!(cmd.tool, "scene_hierarchy");
            cmd.send_result(ToolOutput::Json(json!({ "scenes": ["Main"] })));
        });
        let hier_raw = router
            .handle_message(
                r#"{"jsonrpc":"2.0","id":22,"method":"resources/read","params":{"uri":"unbound://scene/hierarchy"}}"#,
            )
            .unwrap();
        worker.join().unwrap();
        let hier_val: Value = serde_json::from_str(&hier_raw).unwrap();
        assert!(
            hier_val["result"]["contents"][0]["text"]
                .as_str()
                .unwrap()
                .contains("Main")
        );
    }

    #[test]
    fn compact_and_full_tools_list_modes() {
        let (_shared, compact_router, _rx) = test_router();
        assert_eq!(compact_router.tools_mode(), McpToolsMode::Compact);

        let compact_raw = compact_router
            .handle_message(r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#)
            .unwrap();
        let compact_val: Value = serde_json::from_str(&compact_raw).unwrap();
        let compact_tools_arr = compact_val["result"]["tools"].as_array().unwrap();
        assert_eq!(compact_tools_arr.len(), 17);
        assert!(compact_tools_arr.len() <= 18);
        assert!(
            compact_raw.len() <= 14_336,
            "compact tools/list JSON-RPC response must be <= 14 KB, got {} bytes",
            compact_raw.len()
        );
        let compact_names: Vec<&str> = compact_tools_arr
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert!(compact_names.contains(&"tool_search"));
        assert!(compact_names.contains(&"tool_call"));
        assert!(compact_names.contains(&"session_status"));
        assert!(compact_names.contains(&"batch_execute"));
        assert!(!compact_names.contains(&"navmesh_bake"));
        assert!(!compact_names.contains(&"terrain_create"));

        let shared_full = Arc::new(SharedState::new());
        let (tx_full, _rx_full) = mpsc::channel();
        let full_router = Router::with_tools_mode(shared_full, tx_full, McpToolsMode::Full);
        assert_eq!(full_router.tools_mode(), McpToolsMode::Full);
        let full_raw = full_router
            .handle_message(r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#)
            .unwrap();
        let full_val: Value = serde_json::from_str(&full_raw).unwrap();
        let full_tools_arr = full_val["result"]["tools"].as_array().unwrap();
        assert!(full_tools_arr.len() >= 148 + 11 + 2);
        assert!(
            full_raw.len() as f64 / compact_raw.len() as f64 >= 8.0,
            "expected >8x reduction: compact={} bytes, full={} bytes",
            compact_raw.len(),
            full_raw.len()
        );
    }

    #[test]
    fn tool_search_and_tool_call_and_domain_facades_dispatch_cleanly() {
        let (shared, router, rx) = test_router();
        shared.set_phase(SessionPhase::Compiling);

        // tool_search works immediately even while compiling.
        let dir_raw = router
            .handle_message(
                r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"tool_search","arguments":{}}}"#,
            )
            .unwrap();
        let dir_val: Value = serde_json::from_str(&dir_raw).unwrap();
        assert_eq!(dir_val["result"]["isError"], false);
        let dir_payload: Value =
            serde_json::from_str(dir_val["result"]["content"][0]["text"].as_str().unwrap())
                .unwrap();
        assert_eq!(dir_payload["mode"], "directory");
        assert_eq!(dir_payload["totalUnderlyingTools"], 148);

        let search_raw = router
            .handle_message(
                r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"tool_search","arguments":{"query":"navmesh"}}}"#,
            )
            .unwrap();
        let search_val: Value = serde_json::from_str(&search_raw).unwrap();
        assert_eq!(search_val["result"]["isError"], false);
        let search_payload: Value =
            serde_json::from_str(search_val["result"]["content"][0]["text"].as_str().unwrap())
                .unwrap();
        assert_eq!(search_payload["tools"][0]["name"], "navmesh");

        // tool_call to immediate tool works even while compiling.
        let status_raw = router
            .handle_message(
                r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"tool_call","arguments":{"name":"session_status"}}}"#,
            )
            .unwrap();
        let status_val: Value = serde_json::from_str(&status_raw).unwrap();
        assert_eq!(status_val["result"]["isError"], false);
        let status_payload: Value =
            serde_json::from_str(status_val["result"]["content"][0]["text"].as_str().unwrap())
                .unwrap();
        assert_eq!(status_payload["phase"], "compiling");

        // Recursive tool_call must be rejected cleanly.
        let rec_raw = router
            .handle_message(
                r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"tool_call","arguments":{"name":"tool_call","arguments":{"name":"session_status"}}}}"#,
            )
            .unwrap();
        let rec_val: Value = serde_json::from_str(&rec_raw).unwrap();
        assert_eq!(rec_val["result"]["isError"], true);
        let rec_payload: Value =
            serde_json::from_str(rec_val["result"]["content"][0]["text"].as_str().unwrap())
                .unwrap();
        assert_eq!(rec_payload["code"], "recursive_tool_call");

        // Unknown tool via tool_call returns structured tool error; unknown direct tool returns INVALID_PARAMS.
        let unk_via_meta: Value = serde_json::from_str(
            &router
                .handle_message(
                    r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"tool_call","arguments":{"name":"nonexistent_xyz"}}}"#,
                )
                .unwrap(),
        )
        .unwrap();
        assert_eq!(unk_via_meta["result"]["isError"], true);
        let unk_payload: Value = serde_json::from_str(
            unk_via_meta["result"]["content"][0]["text"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(unk_payload["code"], "unknown_tool");

        let unk_direct: Value = serde_json::from_str(
            &router
                .handle_message(
                    r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"nonexistent_xyz"}}"#,
                )
                .unwrap(),
        )
        .unwrap();
        assert_eq!(unk_direct["error"]["code"], INVALID_PARAMS);

        // Switch to Edit phase and verify main-thread dispatch for:
        // 1) tool_call -> domain tool
        // 2) direct domain tool
        // 3) direct non-eager underlying tool
        // 4) batch_execute with mixed domain + underlying tools
        shared.set_phase(SessionPhase::Edit);

        let worker = thread::spawn(move || {
            let cmd1 = rx.recv().unwrap();
            assert_eq!(cmd1.tool, "navmesh_bake");
            assert_eq!(cmd1.arguments["agentRadius"], 0.6);
            cmd1.send_result(ToolOutput::Json(json!({ "baked": true })));

            let cmd2 = rx.recv().unwrap();
            assert_eq!(cmd2.tool, "tags_layers_get");
            cmd2.send_result(ToolOutput::Json(json!({ "tags": ["Untagged"] })));

            let cmd3 = rx.recv().unwrap();
            assert_eq!(cmd3.tool, "terrain_create");
            assert_eq!(cmd3.arguments["name"], "Hills");
            cmd3.send_result(ToolOutput::Json(json!({ "name": "Hills" })));

            let cmd4 = rx.recv().unwrap();
            assert_eq!(cmd4.tool, "batch_execute");
            let ops = cmd4.arguments["operations"].as_array().unwrap();
            assert_eq!(ops.len(), 2);
            assert_eq!(ops[0]["tool"], "material_create");
            assert_eq!(ops[0]["arguments"]["path"], "Assets/M.mat");
            assert_eq!(ops[1]["tool"], "prefab_create");
            assert_eq!(ops[1]["arguments"]["targetId"], "$0.id");
            cmd4.send_result(ToolOutput::Json(json!({ "succeeded": 2, "failed": 0 })));
        });

        let r1: Value = serde_json::from_str(
            &router
                .handle_message(
                    r#"{"jsonrpc":"2.0","id":10,"method":"tools/call","params":{"name":"tool_call","arguments":{"name":"navmesh","arguments":{"action":"bake","params":{"agentRadius":0.6}}}}}"#,
                )
                .unwrap(),
        )
        .unwrap();
        assert_eq!(r1["result"]["isError"], false);

        let r2: Value = serde_json::from_str(
            &router
                .handle_message(
                    r#"{"jsonrpc":"2.0","id":11,"method":"tools/call","params":{"name":"settings","arguments":{"domain":"tags_layers","action":"get"}}}"#,
                )
                .unwrap(),
        )
        .unwrap();
        assert_eq!(r2["result"]["isError"], false);

        let r3: Value = serde_json::from_str(
            &router
                .handle_message(
                    r#"{"jsonrpc":"2.0","id":12,"method":"tools/call","params":{"name":"terrain_create","arguments":{"name":"Hills"}}}"#,
                )
                .unwrap(),
        )
        .unwrap();
        assert_eq!(r3["result"]["isError"], false);

        let r4: Value = serde_json::from_str(
            &router
                .handle_message(
                    r#"{"jsonrpc":"2.0","id":13,"method":"tools/call","params":{"name":"batch_execute","arguments":{"operations":[{"tool":"material","arguments":{"action":"create","params":{"path":"Assets/M.mat"}}},{"tool":"prefab","arguments":{"action":"create","params":{"targetId":"$0.id"}}}]}}}"#,
                )
                .unwrap(),
        )
        .unwrap();
        assert_eq!(r4["result"]["isError"], false);

        worker.join().unwrap();
    }

    #[test]
    fn tool_call_and_batch_execute_validation_edge_cases_never_dispatch_to_main_thread() {
        let (shared, router, rx) = test_router();
        shared.set_phase(SessionPhase::Compiling);

        // tool_call -> tool_search works during busy phase, and null arguments default to {}.
        let via_tc: Value = serde_json::from_str(
            &router
                .handle_message(
                    r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"tool_call","arguments":{"name":"tool_search","arguments":null}}}"#,
                )
                .unwrap(),
        )
        .unwrap();
        assert_eq!(via_tc["result"]["isError"], false);
        let via_tc_payload: Value =
            serde_json::from_str(via_tc["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(via_tc_payload["mode"], "directory");

        // tool_call edge cases: unknown top-level param, non-object arguments.
        let extra_param: Value = serde_json::from_str(
            &router
                .handle_message(
                    r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"tool_call","arguments":{"name":"session_status","extra":true}}}"#,
                )
                .unwrap(),
        )
        .unwrap();
        assert_eq!(extra_param["result"]["isError"], true);
        let extra_payload: Value = serde_json::from_str(
            extra_param["result"]["content"][0]["text"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(extra_payload["code"], "invalid_argument");

        let non_obj_args: Value = serde_json::from_str(
            &router
                .handle_message(
                    r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"tool_call","arguments":{"name":"session_status","arguments":[1,2,3]}}}"#,
                )
                .unwrap(),
        )
        .unwrap();
        assert_eq!(non_obj_args["result"]["isError"], true);
        let non_obj_payload: Value = serde_json::from_str(
            non_obj_args["result"]["content"][0]["text"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(non_obj_payload["code"], "invalid_argument");

        shared.set_phase(SessionPhase::Edit);

        // tool_call("batch_execute", ...) rejects recursive batch_execute, tool_call, tool_search,
        // and valid op 0 + invalid domain op 1 up front WITHOUT sending anything to main thread.
        for (id, ops_json, expected_code, expected_index) in [
            (
                10,
                r#"[{"tool":"batch_execute","arguments":{"operations":[]}},{"tool":"tool_call","arguments":{"name":"shader_list"}}]"#,
                "recursive_batch",
                0,
            ),
            (
                11,
                r#"[{"tool":"tool_call","arguments":{"name":"shader_list"}}]"#,
                "disallowed_in_batch",
                0,
            ),
            (
                12,
                r#"[{"tool":"tool_search","arguments":{}}]"#,
                "disallowed_in_batch",
                0,
            ),
            (
                13,
                r#"[{"tool":"gameobject_create","arguments":{"name":"ShouldNotRun"}},{"tool":"prefab","arguments":{"action":"invalid_action"}}]"#,
                "invalid_argument",
                1,
            ),
        ] {
            let msg = format!(
                r#"{{"jsonrpc":"2.0","id":{id},"method":"tools/call","params":{{"name":"tool_call","arguments":{{"name":"batch_execute","arguments":{{"operations":{ops_json}}}}}}}}}"#
            );
            let resp: Value = serde_json::from_str(&router.handle_message(&msg).unwrap()).unwrap();
            assert_eq!(resp["result"]["isError"], true);
            let payload: Value =
                serde_json::from_str(resp["result"]["content"][0]["text"].as_str().unwrap())
                    .unwrap();
            assert_eq!(payload["code"], expected_code);
            assert_eq!(payload["details"]["index"], expected_index);
        }

        assert!(
            rx.try_recv().is_err(),
            "invalid batch_execute requests must never dispatch commands to the main thread"
        );
    }

    #[test]
    fn resolves_heavy_lifecycle_and_override_timeouts() {
        use crate::tools::{DEFAULT_COMMAND_TIMEOUT_MS, DEFAULT_LIFECYCLE_COMMAND_TIMEOUT_MS};

        // Heavy lifecycle tools default to 180s so large projects under load do not spuriously time out.
        for tool in [
            "play_enter",
            "play_stop",
            "tests_run",
            "scripts_compile",
            "scene_open",
            "scene_save",
            "scene_save_as",
            "scene_save_all",
            "asset_refresh",
            "asset_reimport",
            "navmesh_bake",
        ] {
            assert_eq!(
                resolve_tool_timeout_ms(tool, &json!({}), None),
                DEFAULT_LIFECYCLE_COMMAND_TIMEOUT_MS,
                "expected 180s default timeout for {tool}"
            );
        }

        // Ordinary tools keep the 30s default.
        assert_eq!(
            resolve_tool_timeout_ms("gameobject_create", &json!({}), None),
            DEFAULT_COMMAND_TIMEOUT_MS
        );

        // Explicit timeoutMs argument always overrides defaults and env override.
        assert_eq!(
            resolve_tool_timeout_ms("play_enter", &json!({ "timeoutMs": 45_000 }), Some(240_000)),
            45_000
        );

        // Zero timeoutMs falls back to resolved default rather than timing out immediately.
        assert_eq!(
            resolve_tool_timeout_ms("play_enter", &json!({ "timeoutMs": 0 }), None),
            DEFAULT_LIFECYCLE_COMMAND_TIMEOUT_MS
        );

        // Environment override raises/sets default for non-build-run tools.
        assert_eq!(
            resolve_tool_timeout_ms("play_enter", &json!({}), Some(240_000)),
            240_000
        );
        assert_eq!(
            resolve_tool_timeout_ms("gameobject_create", &json!({}), Some(90_000)),
            90_000
        );

        // build action=run still respects timeoutSeconds + 10s slack.
        assert_eq!(
            resolve_tool_timeout_ms(
                "build",
                &json!({ "action": "run", "timeoutSeconds": 120 }),
                Some(60_000)
            ),
            130_000
        );
    }

    #[test]
    fn timed_out_write_command_is_skipped_on_drain_so_retry_creates_one_object_and_one_undo_step() {
        let (shared, router, rx) = test_router();
        shared.set_phase(SessionPhase::Edit);

        // Pause consumer: send a write command with a short 25ms timeout.
        let first_raw = router
            .handle_message_for_session(
                "sess-1",
                r#"{"jsonrpc":"2.0","id":100,"method":"tools/call","params":{"name":"gameobject_create","arguments":{"name":"RetryCube","timeoutMs":25}}}"#,
            )
            .unwrap();
        let first_val: Value = serde_json::from_str(&first_raw).unwrap();
        assert_eq!(first_val["result"]["isError"], true);
        let first_err: Value =
            serde_json::from_str(first_val["result"]["content"][0]["text"].as_str().unwrap())
                .unwrap();
        assert_eq!(first_err["code"], "timeout");
        assert_eq!(first_err["details"]["state"], "expired");
        assert_eq!(first_err["details"]["executed"], false);
        assert_eq!(first_err["details"]["inFlight"], false);

        // Client retries after receiving the timeout error.
        let retry_router = Arc::clone(&router);
        let retry_client = thread::spawn(move || {
            retry_router
                .handle_message_for_session(
                    "sess-1",
                    r#"{"jsonrpc":"2.0","id":101,"method":"tools/call","params":{"name":"gameobject_create","arguments":{"name":"RetryCube","timeoutMs":5000}}}"#,
                )
                .unwrap()
        });

        // Wait until both the timed-out command and the retry are queued, then resume consumer
        // using the same atomic `try_claim()` gate used by both idle and main-loop drain paths.
        let mut created_objects: Vec<String> = Vec::new();
        let mut undo_steps: usize = 0;
        let mut skipped_expired: usize = 0;

        for _ in 0..2 {
            let cmd = rx
                .recv_timeout(Duration::from_secs(5))
                .expect("expected queued command");
            match cmd.try_claim() {
                Ok(()) => {
                    assert_eq!(cmd.tool, "gameobject_create");
                    assert_eq!(cmd.request_id(), &json!(101));
                    let name = cmd.arguments["name"].as_str().unwrap().to_string();
                    created_objects.push(name.clone());
                    undo_steps += 1;
                    cmd.send_result(ToolOutput::Json(json!({ "name": name, "instanceId": 1 })));
                }
                Err(CommandState::Expired) => {
                    assert_eq!(cmd.request_id(), &json!(100));
                    skipped_expired += 1;
                }
                Err(other) => panic!("unexpected command state: {other:?}"),
            }
        }

        let retry_raw = retry_client.join().unwrap();
        let retry_val: Value = serde_json::from_str(&retry_raw).unwrap();
        assert_eq!(retry_val["result"]["isError"], false);
        assert_eq!(skipped_expired, 1);
        assert_eq!(
            created_objects,
            vec!["RetryCube".to_string()],
            "exactly 1 object must be created across timed-out attempt + retry"
        );
        assert_eq!(
            undo_steps, 1,
            "exactly 1 Undo step must be recorded across timed-out attempt + retry"
        );
    }

    #[test]
    fn claimed_in_flight_command_is_not_rolled_back_on_cancel_or_timeout() {
        let (shared, router, rx) = test_router();
        shared.set_phase(SessionPhase::Edit);

        let r_call = Arc::clone(&router);
        let client = thread::spawn(move || {
            r_call
                .handle_message_for_session(
                    "sess-inflight",
                    r#"{"jsonrpc":"2.0","id":200,"method":"tools/call","params":{"name":"gameobject_create","arguments":{"name":"SlowObj","timeoutMs":60}}}"#,
                )
                .unwrap()
        });

        let cmd = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        // Consumer claims the command BEFORE cancel or timeout occurs.
        assert_eq!(cmd.try_claim(), Ok(()));
        assert_eq!(cmd.state(), CommandState::Claimed);

        // Client sends notifications/cancelled after execution has already started.
        assert!(
            router
                .handle_message_for_session(
                    "sess-inflight",
                    r#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":200,"reason":"too slow"}}"#,
                )
                .is_none()
        );
        // State MUST stay Claimed — never retroactively transitioned to Cancelled.
        assert_eq!(cmd.state(), CommandState::Claimed);

        // Wait for the client's 60ms timeout to expire while the handler is still in-flight.
        let resp_raw = client.join().unwrap();
        let resp_val: Value = serde_json::from_str(&resp_raw).unwrap();
        assert_eq!(resp_val["result"]["isError"], true);
        let err_payload: Value =
            serde_json::from_str(resp_val["result"]["content"][0]["text"].as_str().unwrap())
                .unwrap();
        assert_eq!(err_payload["code"], "timeout");
        assert_eq!(err_payload["details"]["state"], "in_flight");
        assert_eq!(err_payload["details"]["inFlight"], true);
        assert_eq!(err_payload["details"]["outcomeUncertain"], true);

        // Handler finishes later and sends result cleanly without panic or rollback.
        assert_eq!(cmd.state(), CommandState::Claimed);
        cmd.send_result(ToolOutput::Json(json!({ "name": "SlowObj" })));
    }

    #[test]
    fn concurrent_claim_vs_cancel_and_expire_is_mutually_exclusive() {
        use std::sync::Barrier;

        for iter in 0..200u64 {
            let deadline = Instant::now() + Duration::from_secs(10);
            let control = Arc::new(CommandControl::new("sess", json!(iter), deadline));
            let barrier = Arc::new(Barrier::new(2));

            let c_claim = Arc::clone(&control);
            let b_claim = Arc::clone(&barrier);
            let claimer = thread::spawn(move || {
                b_claim.wait();
                c_claim.try_claim()
            });

            let c_abort = Arc::clone(&control);
            let b_abort = Arc::clone(&barrier);
            let aborter = thread::spawn(move || {
                b_abort.wait();
                if iter % 2 == 0 {
                    c_abort.try_cancel()
                } else {
                    c_abort.try_expire()
                }
            });

            let claim_res = claimer.join().unwrap();
            let abort_res = aborter.join().unwrap();
            assert_ne!(
                claim_res.is_ok(),
                abort_res.is_ok(),
                "exactly one of claim or cancel/expire must succeed (iter {iter})"
            );
            if claim_res.is_ok() {
                assert_eq!(control.state(), CommandState::Claimed);
                assert_eq!(abort_res, Err(CommandState::Claimed));
            } else {
                let expected = if iter % 2 == 0 {
                    CommandState::Cancelled
                } else {
                    CommandState::Expired
                };
                assert_eq!(control.state(), expected);
                assert_eq!(claim_res, Err(expected));
            }
        }
    }

    #[test]
    fn two_sessions_with_identical_request_ids_cancel_and_close_independently() {
        let (shared, router, rx) = test_router();
        shared.set_phase(SessionPhase::Edit);

        // Both clients send a write request with identical JSON-RPC id = 7.
        let r_a = Arc::clone(&router);
        let client_a = thread::spawn(move || {
            r_a.handle_message_for_session(
                "client-a",
                r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"gameobject_create","arguments":{"name":"FromA","timeoutMs":5000}}}"#,
            )
            .unwrap()
        });
        let cmd_a = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(cmd_a.session_id(), "client-a");
        assert_eq!(cmd_a.request_id(), &json!(7));

        let r_b = Arc::clone(&router);
        let client_b = thread::spawn(move || {
            r_b.handle_message_for_session(
                "client-b",
                r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"gameobject_create","arguments":{"name":"FromB","timeoutMs":5000}}}"#,
            )
            .unwrap()
        });
        let cmd_b = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(cmd_b.session_id(), "client-b");
        assert_eq!(cmd_b.request_id(), &json!(7));

        // Cancel requestId 7 on client-a ONLY.
        assert!(
            router
                .handle_message_for_session(
                    "client-a",
                    r#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":7,"reason":"client A aborted"}}"#,
                )
                .is_none()
        );

        // client-a unblocks immediately with cancelled error; cmd_a cannot be claimed.
        let resp_a: Value = serde_json::from_str(&client_a.join().unwrap()).unwrap();
        assert_eq!(resp_a["result"]["isError"], true);
        let err_a: Value =
            serde_json::from_str(resp_a["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(err_a["code"], "cancelled");
        assert_eq!(err_a["details"]["executed"], false);
        assert_eq!(cmd_a.try_claim(), Err(CommandState::Cancelled));

        // client-b's request with the SAME id = 7 is still Pending and claims & executes cleanly!
        assert_eq!(cmd_b.state(), CommandState::Pending);
        assert_eq!(cmd_b.try_claim(), Ok(()));
        cmd_b.send_result(ToolOutput::Json(json!({ "name": "FromB" })));
        let resp_b: Value = serde_json::from_str(&client_b.join().unwrap()).unwrap();
        assert_eq!(resp_b["result"]["isError"], false);

        // Session close drops all pending commands for the closed session without affecting peers.
        let r_c1 = Arc::clone(&router);
        let client_c1 = thread::spawn(move || {
            r_c1.handle_message_for_session(
                "closing-session",
                r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"gameobject_create","arguments":{"name":"Drop1","timeoutMs":5000}}}"#,
            )
            .unwrap()
        });
        let cmd_c1 = rx.recv_timeout(Duration::from_secs(5)).unwrap();

        let r_c2 = Arc::clone(&router);
        let client_c2 = thread::spawn(move || {
            r_c2.handle_message_for_session(
                "closing-session",
                r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"gameobject_create","arguments":{"name":"Drop2","timeoutMs":5000}}}"#,
            )
            .unwrap()
        });
        let cmd_c2 = rx.recv_timeout(Duration::from_secs(5)).unwrap();

        let r_keep = Arc::clone(&router);
        let client_keep = thread::spawn(move || {
            r_keep
                .handle_message_for_session(
                    "staying-session",
                    r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"gameobject_create","arguments":{"name":"KeepMe","timeoutMs":5000}}}"#,
                )
                .unwrap()
        });
        let cmd_keep = rx.recv_timeout(Duration::from_secs(5)).unwrap();

        let closed = router.close_session("closing-session");
        assert_eq!(closed.cancelled, 2);
        assert_eq!(closed.already_claimed, 0);

        assert_eq!(cmd_c1.try_claim(), Err(CommandState::Cancelled));
        assert_eq!(cmd_c2.try_claim(), Err(CommandState::Cancelled));
        for raw in [client_c1.join().unwrap(), client_c2.join().unwrap()] {
            let val: Value = serde_json::from_str(&raw).unwrap();
            assert_eq!(val["result"]["isError"], true);
            let err: Value =
                serde_json::from_str(val["result"]["content"][0]["text"].as_str().unwrap())
                    .unwrap();
            assert_eq!(err["code"], "cancelled");
        }

        assert_eq!(cmd_keep.try_claim(), Ok(()));
        cmd_keep.send_result(ToolOutput::Json(json!({ "name": "KeepMe" })));
        let keep_val: Value = serde_json::from_str(&client_keep.join().unwrap()).unwrap();
        assert_eq!(keep_val["result"]["isError"], false);
    }

    #[test]
    fn dropping_pending_or_claimed_command_wakes_caller_immediately_with_disconnected() {
        let (shared, router, rx) = test_router();
        shared.set_phase(SessionPhase::Edit);

        for claim_first in [false, true] {
            let r = Arc::clone(&router);
            let started = Instant::now();
            let client = thread::spawn(move || {
                r.handle_message_for_session(
                    "drop-sess",
                    r#"{"jsonrpc":"2.0","id":77,"method":"tools/call","params":{"name":"gameobject_create","arguments":{"name":"Dropped","timeoutMs":30000}}}"#,
                )
                .unwrap()
            });

            let cmd = rx.recv_timeout(Duration::from_secs(5)).unwrap();
            if claim_first {
                assert_eq!(cmd.try_claim(), Ok(()));
            }
            // Drop command without sending a result -> caller MUST wake immediately with "disconnected".
            drop(cmd);

            let raw = client.join().unwrap();
            assert!(
                started.elapsed() < Duration::from_secs(2),
                "dropping McpCommand must not hang until 30s timeout (claim_first={claim_first})"
            );
            let val: Value = serde_json::from_str(&raw).unwrap();
            assert_eq!(val["result"]["isError"], true);
            let inner: Value =
                serde_json::from_str(val["result"]["content"][0]["text"].as_str().unwrap())
                    .unwrap();
            assert_eq!(inner["code"], "disconnected");
        }
    }

    #[test]
    fn cancel_during_busy_phase_wakes_immediately_and_reports_cancelled() {
        let (shared, router, rx) = test_router();
        shared.set_phase(SessionPhase::Compiling);

        let r = Arc::clone(&router);
        let started = Instant::now();
        let client = thread::spawn(move || {
            r.handle_message_for_session(
                "busy-sess",
                r#"{"jsonrpc":"2.0","id":"req-busy","method":"tools/call","params":{"name":"tool_call","arguments":{"name":"gameobject_create","arguments":{"name":"DuringCompile","timeoutMs":30000}}}}"#,
            )
            .unwrap()
        });

        // Wait briefly for the caller to enter active_commands + wait_until_ready_or.
        let cancel_deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let res = router.cancel_request("busy-sess", &json!("req-busy"), Some("stop wait"));
            if res.cancelled == 1 {
                break;
            }
            assert!(
                Instant::now() < cancel_deadline,
                "expected busy-phase request to register in active_commands"
            );
            thread::sleep(Duration::from_millis(5));
        }

        let raw = client.join().unwrap();
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "cancellation during Compiling must wake immediately without waiting 30s"
        );
        let val: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(val["result"]["isError"], true);
        let inner: Value =
            serde_json::from_str(val["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(inner["code"], "cancelled");
        assert!(
            rx.try_recv().is_err(),
            "cancelled busy-phase request must never be enqueued"
        );
    }

    #[test]
    fn string_and_integer_request_ids_and_tool_call_wrapper_cancel_distinctly() {
        let (shared, router, rx) = test_router();
        shared.set_phase(SessionPhase::Edit);

        let r1 = Arc::clone(&router);
        let c_str = thread::spawn(move || {
            r1.handle_message_for_session(
                "mixed-id-sess",
                r#"{"jsonrpc":"2.0","id":"7","method":"tools/call","params":{"name":"tool_call","arguments":{"name":"gameobject_create","arguments":{"name":"StrId","timeoutMs":5000}}}}"#,
            )
            .unwrap()
        });
        let cmd_str = rx.recv_timeout(Duration::from_secs(5)).unwrap();

        let r2 = Arc::clone(&router);
        let c_int = thread::spawn(move || {
            r2.handle_message_for_session(
                "mixed-id-sess",
                r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"gameobject_create","arguments":{"name":"IntId","timeoutMs":5000}}}"#,
            )
            .unwrap()
        });
        let cmd_int = rx.recv_timeout(Duration::from_secs(5)).unwrap();

        // Cancel string "7" ONLY; integer 7 must remain Pending!
        assert!(
            router
                .handle_message_for_session(
                    "mixed-id-sess",
                    r#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":"7"}}"#,
                )
                .is_none()
        );
        assert_eq!(cmd_str.try_claim(), Err(CommandState::Cancelled));
        assert_eq!(cmd_int.try_claim(), Ok(()));
        cmd_int.send_result(ToolOutput::Json(json!({ "name": "IntId" })));

        let str_val: Value = serde_json::from_str(&c_str.join().unwrap()).unwrap();
        assert_eq!(str_val["result"]["isError"], true);
        let str_inner: Value =
            serde_json::from_str(str_val["result"]["content"][0]["text"].as_str().unwrap())
                .unwrap();
        assert_eq!(str_inner["code"], "cancelled");

        let int_val: Value = serde_json::from_str(&c_int.join().unwrap()).unwrap();
        assert_eq!(int_val["result"]["isError"], false);
    }
}

pub(crate) fn resolve_tool_timeout_ms(
    name: &str,
    arguments: &Value,
    env_override_ms: Option<u64>,
) -> u64 {
    if let Some(explicit) = arguments
        .get("timeoutMs")
        .and_then(Value::as_u64)
        .filter(|&ms| ms > 0)
    {
        return explicit;
    }
    if name == "build" {
        let action = arguments
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or("list_targets");
        if action == "run" {
            let secs = arguments
                .get("timeoutSeconds")
                .and_then(Value::as_u64)
                .unwrap_or(crate::facade::DEFAULT_BUILD_TIMEOUT_SECONDS);
            return secs.saturating_mul(1000).saturating_add(10_000);
        }
    }
    env_override_ms.unwrap_or_else(|| default_timeout_ms_for_tool(name))
}
