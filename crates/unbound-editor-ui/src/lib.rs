//! Native Rust GPU Editor GUI (`crates/unbound-editor-ui`) for `unbound edit`.

pub mod app;
pub mod bridge;
mod build_job;
pub mod imgui_stream;
pub mod launcher;
pub mod layout;
pub mod panels;
pub mod shortcuts;
pub mod state;
pub mod theme;
pub mod widgets;

pub use app::EditorApp;
pub use bridge::{EditorBridge, GuiToolRequest, GuiToolResponse, RequestTag};
pub use launcher::{LauncherOptions, LauncherOutcome, ProjectsStore, run_launcher};
pub use theme::{Theme, ThemePreset, ThemeSpec};
