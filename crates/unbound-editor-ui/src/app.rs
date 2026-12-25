//! Top-level native Rust GPU Editor host (`EditorApp`) implementing `unbound_app::overlay::EditorOverlay`.

mod actions;
mod modals;
mod overlay;
mod render;
mod responses;
mod sync;
mod tab_viewer;
mod ui_frame;

pub(crate) use actions::{
    default_save_scene_path, request_prefab_stage_exit, trigger_align_with_view,
    trigger_deselect_all, trigger_move_to_view, trigger_save_active_stage,
    trigger_select_all_hierarchy,
};
pub(crate) use render::{
    can_populate_play_ui_cache, can_reuse_play_ui_cache, compute_viewport_routing_rect,
};
pub use responses::{parse_assets, parse_prefab_overrides, parse_serialized_props};

use crate::{
    bridge::{EditorBridge, NativeGuiResponse},
    imgui_stream,
    layout::{EditorDockLayout, EditorTab},
    panels,
    shortcuts::{self, ShortcutAction},
    state::{ActiveViewportKind, EditorState},
    theme::ThemePreset,
};
#[cfg(test)]
use crate::{
    bridge::{NativeGuiCommand, NativeGuiRequest},
    layout::DockAction,
    state::{
        AssetEntry, DynamicMenuItem, EditorTool, PivotMode, PivotSpace, PrefabStageExitAction,
        ProfilerSample, SerializedProp,
    },
};
#[cfg(test)]
use responses::build_project_folder_children;
#[cfg(test)]
use serde_json::Value;
#[cfg(test)]
use unbound_app::overlay::EditorOverlay;

use overlay::SecondaryOsWindowState;
use render::{PlayUiRenderCache, ViewportGpuTarget};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, atomic::AtomicBool},
    time::{Duration, Instant},
};
use unbound_app::overlay::MonitorWorkArea;

const SAVE_PREFAB_QUIT_LABEL: &str = "Save Prefab Stage (Quit)";
const SAVE_SCENES_QUIT_LABEL: &str = "Save All Scenes (Quit)";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PlayUiCacheKey {
    pub(crate) target_size: (u32, u32),
    pub(crate) ppp_bits: u32,
    pub(crate) scene_tex_id: Option<egui::TextureId>,
    pub(crate) scene_tex_size: (u32, u32),
    pub(crate) game_tex_id: Option<egui::TextureId>,
    pub(crate) game_tex_size: (u32, u32),
    pub(crate) is_paused: bool,
    pub(crate) cursor_locked: bool,
    pub(crate) active_viewport_kind: ActiveViewportKind,
    pub(crate) mutation_rev: u64,
    pub(crate) inspector_rev: u64,
    pub(crate) asset_rev: u64,
    pub(crate) hierarchy_rev: u64,
    pub(crate) session_generation: u64,
    pub(crate) hierarchy_cache_version: u64,
    pub(crate) assets_cache_version: u64,
    pub(crate) console_last_seq: u64,
    pub(crate) console_counts: (usize, usize, usize, usize),
    pub(crate) has_toast: bool,
    pub(crate) pkg_upgrade_banner: (bool, bool),
    pub(crate) show_stats: bool,
}

/// Adaptive Play Mode hierarchy refresh cooldown after the previous snapshot completes:
/// never faster than 250 ms and never spending more than ~10% of frame time (capped at 5 s).
pub(crate) fn play_hierarchy_cooldown(last_duration: Duration) -> Duration {
    last_duration
        .saturating_mul(10)
        .clamp(Duration::from_millis(250), Duration::from_millis(5000))
}

/// Native GPU Editor GUI hosted on top of `unbound-app` and wired to `EditSession` via [`EditorBridge`].
pub struct EditorApp {
    ctx: egui::Context,
    winit_state: Option<egui_winit::State>,
    renderer: Option<egui_wgpu::Renderer>,
    scene_viewport_target: Option<ViewportGpuTarget>,
    game_viewport_target: Option<ViewportGpuTarget>,
    asset_preview_target: Option<ViewportGpuTarget>,
    custom_gui_textures: HashMap<imgui_stream::CustomGuiTextureKey, (ViewportGpuTarget, u64)>,
    state: EditorState,
    layout: EditorDockLayout,
    persist_layout: bool,
    lock_tabs: bool,
    dock_targets: Vec<(EditorTab, usize, bool)>,
    bridge: Arc<EditorBridge>,
    native_response_scratch: Vec<NativeGuiResponse>,
    shortcut_actions_scratch: Vec<ShortcutAction>,
    last_runtime_stats_poll: Instant,
    last_hierarchy_completed: Instant,
    last_hierarchy_duration: Duration,
    hierarchy_in_flight: bool,
    hierarchy_play_deferred: bool,
    hierarchy_force_immediate: bool,
    assets_in_flight: bool,
    inspector_in_flight: bool,
    custom_windows_in_flight: bool,
    runtime_stats_in_flight: bool,
    audio_mixer_in_flight: bool,
    physics_debug_in_flight: bool,
    last_audio_mixer_poll: Instant,
    last_physics_debug_poll: Instant,
    last_profiler_detailed_synced: bool,
    console_loaded_full: bool,
    pre_frame_dispatched: bool,
    last_status_snapshot_rev: u64,
    had_selection_sync_pending: bool,
    last_scene_window_mode: ActiveViewportKind,
    last_render_both_viewports: bool,
    last_render_scene_in_play: bool,
    last_synced_game_viewport_size: (u32, u32),
    last_synced_scene_viewport_size: (u32, u32),
    native_shortcuts_synced: bool,
    maximized_for_play: bool,
    rmb_held: bool,
    was_viewport_dragging: bool,
    frame_counter: u64,
    reopen_launcher_flag: Arc<AtomicBool>,
    prewarm_modal: panels::prewarm_modal::PrewarmModalState,
    play_ui_cache: Option<PlayUiRenderCache>,
    play_ui_cache_dirty: bool,
    secondary_os_windows: HashMap<u64, SecondaryOsWindowState>,
    pending_secondary_opens: HashSet<u64>,
    monitors: Vec<MonitorWorkArea>,
    scene_viewport_window: Option<u64>,
    game_viewport_window: Option<u64>,
    scene_viewport_ppp: f32,
    game_viewport_ppp: f32,
    window_wants_kb: HashMap<Option<u64>, bool>,
    main_window_focused: bool,
    step_counter: u64,
    last_gpu_blit_step: u64,
    frame_timing_recorded_this_step: bool,
}

impl EditorApp {
    pub fn new(
        bridge: Arc<EditorBridge>,
        initial_theme: ThemePreset,
        reopen_launcher_flag: Arc<AtomicBool>,
    ) -> Self {
        Self::new_with_persistence(bridge, initial_theme, reopen_launcher_flag, true)
    }

    /// Creates a headless overlay instance using a fresh default layout that never loads or
    /// overwrites the user's persisted Editor dock layout on disk.
    pub fn new_headless(
        bridge: Arc<EditorBridge>,
        initial_theme: ThemePreset,
        reopen_launcher_flag: Arc<AtomicBool>,
    ) -> Self {
        Self::new_with_persistence(bridge, initial_theme, reopen_launcher_flag, false)
    }

    fn new_with_persistence(
        bridge: Arc<EditorBridge>,
        initial_theme: ThemePreset,
        reopen_launcher_flag: Arc<AtomicBool>,
        persist_layout: bool,
    ) -> Self {
        let ctx = egui::Context::default();
        // Multi-window Editor UI manages its own native OS secondary windows via `unbound-app`
        // while sharing this single `egui::Context` and `egui_wgpu::Renderer` (and all GPU textures).
        ctx.set_embed_viewports(false);
        let mut state = EditorState::new(initial_theme);
        state.preferences = panels::preferences::EditorPreferences::load_default();
        if let Some(saved_preset) = state.preferences.general.theme_preset {
            state.set_theme_preset(saved_preset);
        }
        state.preferences.clone().apply_to_state(&mut state);
        state.shortcuts_store = shortcuts::ShortcutProfileStore::load_default();
        state.recompile_shortcuts();
        state.theme.apply_to_egui(&ctx);
        if let Ok(section_env) = std::env::var("UNBOUND_EDIT_PREFS_SECTION") {
            let sec = match section_env.trim().to_ascii_lowercase().as_str() {
                "general" => Some(panels::preferences::PreferencesSection::General),
                "external" | "external_tools" | "externaltools" => {
                    Some(panels::preferences::PreferencesSection::ExternalTools)
                }
                "colors" => Some(panels::preferences::PreferencesSection::Colors),
                "scene" | "scene_view" | "sceneview" => {
                    Some(panels::preferences::PreferencesSection::SceneView)
                }
                "cache" | "gi_cache" | "gicache" => {
                    Some(panels::preferences::PreferencesSection::GiCacheAndAssetPipeline)
                }
                "diagnostics" => Some(panels::preferences::PreferencesSection::Diagnostics),
                _ => None,
            };
            if let Some(s) = sec {
                state.preferences_ui.active_section = s;
            }
        }
        if let Ok(initial_asset) = std::env::var("UNBOUND_EDIT_SELECT_ASSET")
            && !initial_asset.is_empty()
        {
            state.selected_asset_path = Some(initial_asset.clone());
            state.asset_preview.select_asset(&initial_asset);
            if let Ok(ch) = std::env::var("UNBOUND_EDIT_PREVIEW_CHANNEL")
                && let Ok(mask) = ch.parse::<u8>()
            {
                state.asset_preview.channel_mask = mask.min(5);
            }
            state.inspector_dirty = true;
        }
        let mut layout = if persist_layout {
            EditorDockLayout::new()
        } else {
            EditorDockLayout::from_preset(crate::layout::LayoutPreset::Default)
        };
        let has_layout_env_override = apply_layout_env_overrides(
            &mut layout,
            &mut state,
            std::env::var("UNBOUND_EDIT_LAYOUT").ok().as_deref(),
            std::env::var("UNBOUND_EDIT_OPEN_TABS").ok().as_deref(),
            std::env::var("UNBOUND_EDIT_POPOUT_TABS").ok().as_deref(),
        );
        let persist_layout = persist_layout && !has_layout_env_override;
        let now = Instant::now();
        Self {
            ctx,
            winit_state: None,
            renderer: None,
            scene_viewport_target: None,
            game_viewport_target: None,
            asset_preview_target: None,
            custom_gui_textures: HashMap::new(),
            state,
            layout,
            persist_layout,
            lock_tabs: false,
            dock_targets: Vec::new(),
            bridge,
            native_response_scratch: Vec::with_capacity(32),
            shortcut_actions_scratch: Vec::with_capacity(16),
            last_runtime_stats_poll: now - Duration::from_secs(5),
            last_hierarchy_completed: now - Duration::from_secs(5),
            last_hierarchy_duration: Duration::ZERO,
            hierarchy_in_flight: false,
            hierarchy_play_deferred: false,
            hierarchy_force_immediate: true,
            assets_in_flight: false,
            inspector_in_flight: false,
            custom_windows_in_flight: false,
            runtime_stats_in_flight: false,
            audio_mixer_in_flight: false,
            physics_debug_in_flight: false,
            last_audio_mixer_poll: now - Duration::from_secs(5),
            last_physics_debug_poll: now - Duration::from_secs(5),
            last_profiler_detailed_synced: false,
            console_loaded_full: false,
            pre_frame_dispatched: false,
            last_status_snapshot_rev: u64::MAX,
            had_selection_sync_pending: false,
            last_scene_window_mode: ActiveViewportKind::Scene,
            last_render_both_viewports: false,
            last_render_scene_in_play: false,
            last_synced_game_viewport_size: (0, 0),
            last_synced_scene_viewport_size: (0, 0),
            native_shortcuts_synced: false,
            maximized_for_play: false,
            rmb_held: false,
            was_viewport_dragging: false,
            frame_counter: 0,
            reopen_launcher_flag,
            prewarm_modal: panels::prewarm_modal::PrewarmModalState::default(),
            play_ui_cache: None,
            play_ui_cache_dirty: true,
            secondary_os_windows: HashMap::new(),
            pending_secondary_opens: HashSet::new(),
            monitors: Vec::new(),
            scene_viewport_window: None,
            game_viewport_window: None,
            scene_viewport_ppp: 1.0,
            game_viewport_ppp: 1.0,
            window_wants_kb: HashMap::new(),
            main_window_focused: true,
            step_counter: 0,
            last_gpu_blit_step: u64::MAX,
            frame_timing_recorded_this_step: false,
        }
    }

    /// Attaches a live [`unbound_runtime::prewarm::PrewarmProgressHandle`] so `EditorApp` renders
    /// the native Unity-style "Importing Assets" modal while upfront prewarming runs in the
    /// background (zero JSON, zero per-frame allocations).
    pub fn with_prewarm_progress(
        mut self,
        handle: Option<unbound_runtime::prewarm::PrewarmProgressHandle>,
    ) -> Self {
        self.prewarm_modal.set_handle(handle);
        self
    }

    /// Replaces the tracked upfront prewarm progress handle at runtime.
    pub fn set_prewarm_progress(
        &mut self,
        handle: Option<unbound_runtime::prewarm::PrewarmProgressHandle>,
    ) {
        self.prewarm_modal.set_handle(handle);
    }

    /// Attaches typed [`unbound_project::PackageVersionUpgrade`] records resolved on project open
    /// so `EditorApp` renders the non-blocking upgrade info banner on first open (zero JSON).
    pub fn with_package_version_upgrades(
        mut self,
        upgrades: Vec<unbound_project::PackageVersionUpgrade>,
        unbound_dir: std::path::PathBuf,
    ) -> Self {
        self.state.package_upgrade_banner =
            crate::state::PackageUpgradeBannerState::from_project(upgrades, unbound_dir);
        self
    }

    /// Records one engine-step wall-clock frame interval into the Game View Statistics
    /// `fps_smoothed` / `frame_ms_smoothed` EMA. Called once per engine step (even when a
    /// non-blocking `AutoNoVsync` swapchain present is skipped) so Stats FPS always reflects the
    /// real engine frame rate rather than a throttled swapchain blit cadence.
    pub(crate) fn record_engine_frame_timing(&mut self, now: Instant) {
        self.frame_counter = self.frame_counter.wrapping_add(1);
        let dt_ms = now
            .saturating_duration_since(self.state.last_frame_instant)
            .as_secs_f32()
            * 1000.0;
        self.state.last_frame_instant = now;
        if dt_ms > 0.05 && dt_ms < 500.0 {
            self.state.frame_ms_smoothed = self.state.frame_ms_smoothed * 0.9 + dt_ms * 0.1;
            self.state.fps_smoothed = (1000.0 / self.state.frame_ms_smoothed.max(0.1)).min(999.0);
        }
    }

    fn apply_pending_layout_actions(&mut self) {
        let tabs = std::mem::take(&mut self.state.pending_open_tabs);
        for tab in tabs {
            self.layout.focus_or_open(tab);
        }
        if let Some(preset) = self.state.pending_layout_preset.take() {
            self.layout.apply_preset(preset);
        }
        if let Some(name) = self.state.pending_load_custom_layout.take() {
            match self.layout.load_custom_layout(&name) {
                Ok(()) => self.state.toast(format!("Loaded layout '{name}'")),
                Err(err) => self.state.toast(format!("Load layout failed: {err}")),
            }
        }
        if let Some(name) = self.state.pending_save_custom_layout.take() {
            match self.layout.save_custom_layout(&name) {
                Ok(saved) => self.state.toast(format!("Saved layout '{saved}'")),
                Err(err) => self.state.toast(format!("Save layout failed: {err}")),
            }
        }
        if let Some(name) = self.state.pending_delete_custom_layout.take() {
            match self.layout.delete_custom_layout(&name) {
                Ok(()) => self.state.toast(format!("Deleted layout '{name}'")),
                Err(err) => self.state.toast(format!("Delete layout failed: {err}")),
            }
        }
        if self.state.pending_save_layout {
            self.state.pending_save_layout = false;
            match self.layout.save_to_disk() {
                Ok(()) => self.state.toast("Layout saved"),
                Err(err) => self.state.toast(format!("Layout save failed: {err}")),
            }
        }
        if self.state.pending_reset_layout {
            self.state.pending_reset_layout = false;
            self.layout
                .apply_preset(crate::layout::LayoutPreset::Default);
            self.state.toast("Layout reset to Default");
        }
        if self.state.pending_dock_all_windows {
            self.state.pending_dock_all_windows = false;
            self.layout.dock_all_secondary_windows();
            self.state.toast("Docked all pop-out windows");
        }
    }

    fn has_unsaved_changes(&self) -> bool {
        self.state.scenes.iter().any(|s| s.is_dirty)
            || (self.state.status.prefab_stage_dirty && !self.state.status.prefab_stage_read_only)
    }
}

fn apply_layout_env_overrides(
    layout: &mut EditorDockLayout,
    state: &mut EditorState,
    preset_env: Option<&str>,
    open_env: Option<&str>,
    popout_env: Option<&str>,
) -> bool {
    let mut overridden = false;
    if let Some(preset_env) = preset_env {
        let preset = match preset_env.trim().to_ascii_lowercase().as_str() {
            "default" => Some(crate::layout::LayoutPreset::Default),
            "2by3" | "2 by 3" | "two_by_three" => Some(crate::layout::LayoutPreset::TwoByThree),
            "4split" | "4 split" | "four_split" => Some(crate::layout::LayoutPreset::FourSplit),
            "tall" => Some(crate::layout::LayoutPreset::Tall),
            "wide" => Some(crate::layout::LayoutPreset::Wide),
            _ => None,
        };
        if let Some(p) = preset {
            layout.apply_preset(p);
            overridden = true;
        }
    }
    if let Some(open_env) = open_env {
        for raw_name in open_env.split(',') {
            if let Some(tab) = EditorTab::from_env_name(raw_name) {
                if matches!(tab, EditorTab::FrameDebugger) {
                    state.frame_debugger_enabled = true;
                }
                let _ = layout.focus_or_open(tab);
                overridden = true;
            }
        }
    }
    if let Some(popout_env) = popout_env {
        for raw_name in popout_env.split(',') {
            if let Some(tab) = EditorTab::from_env_name(raw_name) {
                let _ = layout.pop_out_tab(&tab, None);
                overridden = true;
            }
        }
    }
    overridden
}

#[cfg(test)]
#[path = "visual_test.rs"]
mod visual_test;

#[cfg(test)]
mod tests;
