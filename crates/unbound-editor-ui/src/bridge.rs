//! Lock-free/low-overhead main-thread bridge between `EditorApp` (GUI) and `EditSession` (MCP + CoreCLR).
//!
//! Every GUI user action routes through the exact same 117-tool `EditSession` / `EditMcpBridge`
//! rails as AI MCP clients, guaranteeing 100% live synchronization and shared Undo/Redo.

use serde_json::Value;
use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};
use unbound_mcp::{SharedState, ToolOutput};

/// Tag identifying which GUI cache/panel requested a tool call so responses dispatch cleanly.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RequestTag {
    Hierarchy,
    InspectorProps {
        go_id: String,
        comp_id: String,
    },
    InspectorTransform {
        go_id: String,
    },
    InspectorCustomGui {
        go_id: String,
        comp_id: String,
    },
    PrefabOverrides {
        go_id: String,
    },
    AssetList,
    AssetInfo {
        path: String,
    },
    AssetProps {
        path: String,
    },
    TagsLayers,
    PhysicsSettings,
    BuildSettings,
    QualitySettings,
    PlayerSettings,
    SettingsPage(&'static str),
    SettingsWritten(&'static str),
    RenderSettings,
    PackagesList,
    SceneValidate,
    RuntimeStats,
    AnimationClip {
        path: String,
    },
    AnimatorController {
        path: String,
    },
    DynamicMenus,
    CustomWindowsList,
    CustomWindowRender {
        window_id: String,
    },
    ObjectPickerSearch {
        query_id: u64,
    },
    ScenePickRaycast,
    Action {
        label: String,
        refresh_hierarchy: bool,
        refresh_inspector: bool,
        refresh_assets: bool,
    },
}

/// One queued GUI-originated tool invocation executed on the main thread by `EditSession`.
#[derive(Clone, Debug)]
pub struct GuiToolRequest {
    pub tool: String,
    pub arguments: Value,
    pub tag: RequestTag,
    pub is_mutation: bool,
}

/// Completed tool response returned to `EditorApp` after `EditSession` executes it.
#[derive(Clone, Debug)]
pub struct GuiToolResponse {
    pub tool: String,
    pub tag: RequestTag,
    pub output: ToolOutput,
}

/// Shared channel connecting `EditorApp` and `EditSession` on the main thread.
pub struct EditorBridge {
    shared: Arc<SharedState>,
    pending_requests: Mutex<VecDeque<GuiToolRequest>>,
    pending_responses: Mutex<VecDeque<GuiToolResponse>>,
    mutation_revision: AtomicU64,
    asset_revision: AtomicU64,
    settings_changed: AtomicBool,
    animator_changed: AtomicBool,
}

impl EditorBridge {
    pub fn new(shared: Arc<SharedState>) -> Arc<Self> {
        Arc::new(Self {
            shared,
            pending_requests: Mutex::new(VecDeque::new()),
            pending_responses: Mutex::new(VecDeque::new()),
            mutation_revision: AtomicU64::new(1),
            asset_revision: AtomicU64::new(1),
            settings_changed: AtomicBool::new(false),
            animator_changed: AtomicBool::new(false),
        })
    }

    pub fn shared(&self) -> &Arc<SharedState> {
        &self.shared
    }

    /// Monotonic counter incremented whenever either the GUI OR an external MCP client mutates
    /// the scene, selection, transform, component, or settings.
    pub fn mutation_revision(&self) -> u64 {
        self.mutation_revision.load(Ordering::Acquire)
    }

    pub fn bump_mutation_revision(&self) {
        self.mutation_revision.fetch_add(1, Ordering::AcqRel);
    }

    /// Monotonic counter incremented when assets change (watcher, `asset_*` calls, refresh).
    pub fn asset_revision(&self) -> u64 {
        self.asset_revision.load(Ordering::Acquire)
    }

    pub fn bump_asset_revision(&self) {
        self.asset_revision.fetch_add(1, Ordering::AcqRel);
    }

    /// External edits do not have a GUI response tag. Coalesce invalidations until
    /// the next editor tick, including changes made by Undo and Redo.
    pub fn invalidate_editors(&self, tool: &str) {
        let batch = matches!(tool, "undo" | "redo" | "undo_redo" | "batch_execute");
        if batch
            || matches!(
                tool,
                "project_settings_set"
                    | "player_settings_set"
                    | "build_settings_set"
                    | "quality_settings_set"
                    | "tags_layers_set"
                    | "physics_settings_set"
                    | "render_settings_set"
            )
        {
            self.settings_changed.store(true, Ordering::Release);
        }
        if batch
            || matches!(
                tool,
                "animator_controller_edit" | "animator_controller_create"
            )
        {
            self.animator_changed.store(true, Ordering::Release);
        }
    }
    pub(crate) fn take_editor_changes(&self) -> (bool, bool) {
        (
            self.settings_changed.swap(false, Ordering::AcqRel),
            self.animator_changed.swap(false, Ordering::AcqRel),
        )
    }

    /// Enqueues a read-only tool request from the GUI.
    pub fn request(&self, tool: impl Into<String>, arguments: Value, tag: RequestTag) {
        let mut q = self
            .pending_requests
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        q.push_back(GuiToolRequest {
            tool: tool.into(),
            arguments,
            tag,
            is_mutation: false,
        });
    }

    /// Enqueues a mutating tool request from the GUI.
    pub fn mutate(
        &self,
        tool: impl Into<String>,
        arguments: Value,
        label: impl Into<String>,
        refresh_hierarchy: bool,
        refresh_inspector: bool,
        refresh_assets: bool,
    ) {
        let mut q = self
            .pending_requests
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        q.push_back(GuiToolRequest {
            tool: tool.into(),
            arguments,
            tag: RequestTag::Action {
                label: label.into(),
                refresh_hierarchy,
                refresh_inspector,
                refresh_assets,
            },
            is_mutation: true,
        });
    }

    /// Enqueues a mutating tool request with a custom response tag.
    pub fn mutate_tagged(&self, tool: impl Into<String>, arguments: Value, tag: RequestTag) {
        let mut q = self
            .pending_requests
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        q.push_back(GuiToolRequest {
            tool: tool.into(),
            arguments,
            tag,
            is_mutation: true,
        });
    }

    /// Pops the next queued GUI request (called by `EditSession` each frame).
    pub fn pop_request(&self) -> Option<GuiToolRequest> {
        self.pending_requests
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pop_front()
    }

    /// Pushes a completed response back to `EditorApp` (called by `EditSession`).
    pub fn push_response(&self, resp: GuiToolResponse) {
        self.pending_responses
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push_back(resp);
    }

    /// Drains all completed responses (called by `EditorApp` once per frame).
    pub fn drain_responses(&self, out: &mut Vec<GuiToolResponse>) {
        let mut q = self
            .pending_responses
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        while let Some(resp) = q.pop_front() {
            out.push(resp);
        }
    }
}
