//! Interactive Edit Mode (`unbound edit`) main-thread session driver and MCP command executor.
//!
//! Runs identically inside a live `winit` window (via [`unbound_app::FrameDriver`]) or headless
//! with an offscreen GPU renderer (`--headless`), draining ordered MCP commands deterministically
//! on the engine's main loop while keeping the Rust-hosted MCP server alive across Play transitions,
//! script recompilation, and in-process domain reloads.

mod asset_refs;
mod checkpoint;
mod gui_commands;
mod gui_encode;
mod gui_parsers;
mod gui_reads;
mod mcp;
mod playmode;
mod session;
mod subprocesses;
#[cfg(test)]
mod tests;

use serde_json::Value;
use std::{
    path::PathBuf,
    sync::{Arc, mpsc::SyncSender},
    time::Instant,
};
use unbound_editor_ui::{EditorBridge, RefreshFlags};
use unbound_mcp::{McpServer, ToolOutput};
use unbound_runtime::{
    Game, RenderMode, checkpoint::CheckpointStore, watch::PendingChangeAccumulator,
};

/// Deferred offscreen renderer configuration used by [`RenderMode::OnDemand`] and
/// [`RenderMode::None`] so headless sessions start with zero GPU initialization and lazily
/// create the offscreen renderer only on an explicit render/screenshot request or mode switch.
pub struct LazyRendererConfig {
    pub backend: Arc<unbound_app::backend::GpuBackend>,
    pub shader_roots: Vec<PathBuf>,
    pub shader_compiler: Option<unbound_shaders::Settings>,
    pub metal_packed_measured: bool,
    pub forced_device: bool,
}

fn to_mcp_render_mode(mode: RenderMode) -> unbound_mcp::RenderMode {
    match mode {
        RenderMode::Always => unbound_mcp::RenderMode::Always,
        RenderMode::OnDemand => unbound_mcp::RenderMode::OnDemand,
        RenderMode::None => unbound_mcp::RenderMode::None,
    }
}

enum PendingOp {
    WaitFrames {
        remaining: u32,
        started_frame: u32,
        reply: SyncSender<ToolOutput>,
    },
    InputFrames {
        remaining: u32,
        summary: Value,
        reply: SyncSender<ToolOutput>,
    },
    NativePlayStep {
        remaining: u32,
        label: String,
        refresh: RefreshFlags,
    },
    WaitFor {
        kind: String,
        args: Value,
        after_console_seq: u64,
        deadline: Instant,
        max_frames: u32,
        frames_waited: u32,
        reply: SyncSender<ToolOutput>,
    },
}

pub struct EditSession {
    game: Game,
    mcp: McpServer,
    project_root: PathBuf,
    unbound_dir: PathBuf,
    target: String,
    watch: bool,
    pending_changes: PendingChangeAccumulator,
    width: i32,
    height: i32,
    pending: Option<PendingOp>,
    should_quit: bool,
    last_play_state_flags: u8,
    last_edit_mouse_buttons: u32,
    last_edit_interaction_sync: Instant,
    gui_undo_group_open: bool,
    mcp_undo_group_open: bool,
    gui_bridge: Option<Arc<EditorBridge>>,
    prewarm_progress: Option<unbound_runtime::prewarm::PrewarmProgressHandle>,
    headless_renderer: Option<unbound_app::HeadlessRenderer>,
    lazy_renderer: Option<LazyRendererConfig>,
    render_mode: RenderMode,
    virtual_wall_clock: bool,
    virtual_clock_start_ticks: Option<i64>,
    is_windowed: bool,
    windowed_backend_kind: &'static str,
    checkpoints: CheckpointStore,
}

/// Installs the global log sink forwarding every Unity `Debug.Log*` message into the
/// Rust-owned `ConsoleBuffer` inside `McpServer::shared()`.
pub fn install_console_sink(shared: Arc<unbound_mcp::SharedState>) {
    unbound_runtime::set_log_sink(Some(Arc::new(move |level, text| {
        shared.push_log(level, text);
    })));
}

/// Resolves the frame limit for `unbound edit`, defaulting to 5 frames when `--screenshot` is
/// provided without `--frames` (matching `unbound run`).
pub(crate) fn resolve_edit_frame_limit(
    frames: Option<u32>,
    screenshot: Option<&std::path::Path>,
) -> Option<u32> {
    match (frames, screenshot) {
        (None, Some(_)) => Some(5),
        (frames, _) => frames,
    }
}
