use super::{
    EditorApp, compute_viewport_routing_rect, play_hierarchy_cooldown, responses::parse_vec3,
};
use crate::{
    bridge::{
        EditorCameraPatch, NativeGuiCommand, NativeGuiRequest, RefreshFlags,
        parse_instance_id_from_handle,
    },
    layout::EditorTab,
    state::{
        ActiveViewportKind, EditorTool, GameObjectNode, GamePlayFocusMode, PivotMode, PivotSpace,
        SceneShadingMode,
    },
};
use std::{
    sync::atomic::Ordering,
    time::{Duration, Instant},
};

impl EditorApp {
    pub(super) fn sync_from_shared_and_bridge(&mut self, record_frame_timing: bool) {
        self.sync_shared_and_responses_inner(record_frame_timing, true);
        self.dispatch_bridge_requests();
        self.pre_frame_dispatched = true;
    }

    /// Syncs SharedState status, console tail/panel, and drains completed responses without
    /// re-dispatching periodic polling requests (used post-frame in `render()` so a single frame
    /// never dispatches duplicate bridge reads).
    pub(super) fn sync_shared_and_responses(&mut self, record_frame_timing: bool) {
        self.sync_shared_and_responses_inner(record_frame_timing, !record_frame_timing);
    }

    pub(super) fn sync_shared_and_responses_inner(
        &mut self,
        record_frame_timing: bool,
        scan_idle_console: bool,
    ) {
        if let Some(job) = &mut self.state.build_job
            && job.update()
        {
            let msg = if matches!(job.result, Some(Ok(()))) {
                "Build completed"
            } else {
                "Build failed — see Progress"
            };
            self.state.toast(msg);
        }
        let now = Instant::now();
        if record_frame_timing {
            self.record_engine_frame_timing(now);
        }

        // 1. Read live engine StatusSnapshot from SharedState ONLY when its revision changed
        //    (or an optimistic selection command just settled), avoiding redundant RwLock reads
        //    and serde_json::Value clones twice per frame (`viewport_routing` + `render`).
        //    Check selection ack BEFORE reading the snapshot (acquire-release ordering with
        //    EditSession::exec_native_gui_command) so a stale snapshot never clobbers an
        //    in-flight optimistic Hierarchy selection.
        let selection_sync_pending = self.bridge.has_pending_selection_command();
        let snapshot_rev = self.bridge.shared().snapshot_revision();
        let selection_just_settled = self.had_selection_sync_pending && !selection_sync_pending;
        self.had_selection_sync_pending = selection_sync_pending;
        if snapshot_rev != self.last_status_snapshot_rev || selection_just_settled {
            self.last_status_snapshot_rev = snapshot_rev;
            let was_playing = self.state.status.is_playing;
            let snap = self.bridge.shared().snapshot();
            let now_playing = snap.is_playing;
            let gen_changed = snap.session_generation != self.state.last_seen_generation;
            if gen_changed {
                self.state.last_seen_generation = snap.session_generation;
                self.state.settings_dirty = true;
                self.state.hierarchy_dirty = true;
                self.hierarchy_force_immediate = true;
                self.state.inspector_dirty = true;
                self.state.dynamic_menus_dirty = true;
                self.state.project_thumbnails.invalidate_all();
                self.state.project_sub_assets.clear();
                self.state.project_sub_assets_in_flight.clear();
                if self.state.console_clear_on_recompile {
                    let _ = self.bridge.shared().console_clear();
                    self.state.console_entries.clear();
                    self.state.console_selected_seq = None;
                    self.state.console_counts = self.bridge.shared().console_counts();
                }
            }

            // Handle Play Mode entry / exit focus & layout transitions cleanly.
            if !was_playing && now_playing {
                if self.state.profiler_view.clear_on_play {
                    self.state.profiler_history.clear();
                    self.state.profiler_selected_idx = None;
                }
                match self.state.game_play_mode {
                    GamePlayFocusMode::PlayFocused => {
                        self.layout.focus_or_open(EditorTab::Game);
                        self.state.active_viewport_kind = ActiveViewportKind::Game;
                        self.state.game_viewport_focused = true;
                        self.state.scene_viewport_focused = false;
                    }
                    GamePlayFocusMode::PlayMaximized => {
                        let in_secondary = self
                            .layout
                            .find_tab_window(&EditorTab::Game)
                            .flatten()
                            .is_some();
                        self.layout.focus_or_open(EditorTab::Game);
                        if !in_secondary {
                            self.layout.toggle_maximize_tab(EditorTab::Game);
                            self.maximized_for_play = true;
                        }
                        self.state.active_viewport_kind = ActiveViewportKind::Game;
                        self.state.game_viewport_focused = true;
                        self.state.scene_viewport_focused = false;
                    }
                    GamePlayFocusMode::PlayUnfocused => {}
                }
                if !self.layout.is_tab_visible(&EditorTab::Scene) {
                    self.state.scene_viewport_rect = None;
                }
                self.state.hierarchy_dirty = true;
                self.hierarchy_force_immediate = true;
                self.state.last_play_inspector_refresh = now;
            } else if was_playing && !now_playing {
                if self.maximized_for_play {
                    self.layout.restore_from_maximize();
                    self.maximized_for_play = false;
                }
                self.layout.focus_or_open(EditorTab::Scene);
                self.state.active_viewport_kind = ActiveViewportKind::Scene;
                self.state.scene_viewport_focused = true;
                self.state.game_viewport_focused = false;
                self.state.hierarchy_dirty = true;
                self.hierarchy_force_immediate = true;
                self.state.inspector_dirty = true;
                // Force immediate Scene View sync back to Edit mode.
                self.last_scene_window_mode = ActiveViewportKind::Game;
            }

            // Sync editor camera telemetry, tool, pivot space, pivot mode, and selection from status snapshot.
            self.state.active_tool = EditorTool::from_mcp_str(&snap.editor_tool);
            self.state.pivot_space = PivotSpace::from_mcp_str(&snap.pivot_space);
            if let Some(cam) = snap.editor_camera.as_object() {
                if let Some(pos) = cam.get("position") {
                    self.state.scene_cam_pos = parse_vec3(pos, self.state.scene_cam_pos);
                }
                if let Some(euler) = cam.get("eulerAngles") {
                    self.state.scene_cam_euler = parse_vec3(euler, self.state.scene_cam_euler);
                }
                if let Some(pivot) = cam.get("pivot") {
                    self.state.scene_cam_pivot = parse_vec3(pivot, self.state.scene_cam_pivot);
                }
                if let Some(fov) = cam.get("fov").and_then(|v| v.as_f64()) {
                    self.state.scene_fov = fov as f32;
                }
                if let Some(ortho) = cam.get("orthographic").and_then(|v| v.as_bool()) {
                    self.state.scene_orthographic = ortho;
                }
                if let Some(is_2d) = cam.get("is2D").and_then(|v| v.as_bool()) {
                    self.state.scene_2d_mode = is_2d;
                }
                if let Some(grid) = cam.get("showGrid").and_then(|v| v.as_bool()) {
                    self.state.scene_show_grid = grid;
                }
                if let Some(gp) = cam.get("gridPlane").and_then(|v| v.as_i64()) {
                    self.state.scene_grid_plane = (gp.clamp(0, 2)) as u8;
                }
                if let Some(go) = cam.get("gridOffset") {
                    self.state.scene_grid_offset = parse_vec3(go, self.state.scene_grid_offset);
                }
                if let Some(ms) = cam.get("moveSnap").and_then(|v| v.as_f64()) {
                    self.state.scene_snap_step = (ms as f32).clamp(0.05, 64.0);
                }
                if let Some(se) = cam.get("snapEnabled").and_then(|v| v.as_bool()) {
                    self.state.scene_snap_enabled = se;
                }
                if let Some(ep) = cam.get("consoleErrorPause").and_then(|v| v.as_bool()) {
                    self.state.console_error_pause = ep;
                }
                if let Some(on) = cam.get("showSelectionOutline").and_then(|v| v.as_bool()) {
                    self.state.scene_show_selection_outline = on;
                }
                if let Some(on) = cam.get("showSelectionWire").and_then(|v| v.as_bool()) {
                    self.state.scene_show_selection_wire = on;
                }
                if let Some(on) = cam.get("showColliders").and_then(|v| v.as_bool()) {
                    self.state.scene_show_colliders = on;
                }
                if let Some(on) = cam.get("showMarkers").and_then(|v| v.as_bool()) {
                    self.state.scene_show_markers = on;
                }
                if let Some(gizmos) = cam.get("showGizmos").and_then(|v| v.as_bool()) {
                    self.state.scene_show_gizmos = gizmos;
                }
                if let Some(on) = cam.get("effectsEnabled").and_then(|v| v.as_bool()) {
                    self.state.scene_effects_enabled = on;
                }
                if let Some(on) = cam.get("showSkybox").and_then(|v| v.as_bool()) {
                    self.state.scene_effect_skybox = on;
                }
                if let Some(on) = cam.get("showFog").and_then(|v| v.as_bool()) {
                    self.state.scene_effect_fog = on;
                }
                if let Some(on) = cam.get("showFlares").and_then(|v| v.as_bool()) {
                    self.state.scene_effect_flares = on;
                }
                if let Some(on) = cam.get("showParticles").and_then(|v| v.as_bool()) {
                    self.state.scene_effect_particles = on;
                }
                if let Some(on) = cam.get("showAnimatedMaterials").and_then(|v| v.as_bool()) {
                    self.state.scene_effect_animated_materials = on;
                }
                if let Some(on) = cam.get("showPostProcessing").and_then(|v| v.as_bool()) {
                    self.state.scene_effect_post_processing = on;
                }
                if let Some(on) = cam.get("sceneLighting").and_then(|v| v.as_bool()) {
                    self.state.scene_lighting = on;
                }
                if let Some(on) = cam.get("sceneAudio").and_then(|v| v.as_bool()) {
                    self.state.scene_audio = on;
                }
                if let Some(sh) = cam.get("shadingMode").and_then(|v| v.as_i64()) {
                    self.state.scene_shading = match sh {
                        1 => SceneShadingMode::Wireframe,
                        2 => SceneShadingMode::ShadedWireframe,
                        _ => SceneShadingMode::Shaded,
                    };
                }
                if let Some(speed) = cam.get("flySpeed").and_then(|v| v.as_f64()) {
                    self.state.scene_fly_speed = speed as f32;
                }
                if let Some(locked) = cam.get("lockToSelected").and_then(|v| v.as_bool()) {
                    self.state.scene_lock_to_selected = locked;
                }
                let marquee_active = cam
                    .get("marqueeActive")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                self.state.scene_marquee_rect = if marquee_active {
                    cam.get("marqueeRect")
                        .and_then(|v| v.as_array())
                        .filter(|arr| arr.len() >= 4)
                        .map(|arr| {
                            [
                                arr[0].as_f64().unwrap_or(0.0) as f32,
                                arr[1].as_f64().unwrap_or(0.0) as f32,
                                arr[2].as_f64().unwrap_or(0.0) as f32,
                                arr[3].as_f64().unwrap_or(0.0) as f32,
                            ]
                        })
                } else {
                    None
                };
                if let Some(pm) = cam.get("pivotMode").and_then(|v| v.as_str()) {
                    self.state.pivot_mode = PivotMode::from_mcp_str(pm);
                }
            }
            if !selection_sync_pending
                && (snap.selected_ids != self.state.selected_ids
                    || snap.active_selection_id != self.state.active_selection_id)
            {
                let prev_active = self.state.active_selection_id.clone();
                self.state.selected_ids = snap.selected_ids.clone();
                self.state.active_selection_id = snap.active_selection_id.clone();
                if let Some(new_active) = self.state.active_selection_id.clone() {
                    self.state.selected_asset_path = None;
                    if prev_active.as_deref() != Some(new_active.as_str())
                        && self.state.last_clicked_hierarchy_id.as_deref()
                            != Some(new_active.as_str())
                    {
                        // Selection changed from Scene View click/pick: auto-expand ancestors & scroll!
                        self.state.reveal_in_hierarchy(&new_active);
                    }
                }
                self.state.inspector_dirty = true;
            }
            if snap.prefab_stage_asset_path != self.state.status.prefab_stage_asset_path {
                self.state.hierarchy_dirty = true;
                self.hierarchy_force_immediate = true;
                self.state.inspector_dirty = true;
                if snap.prefab_stage_asset_path.is_some() {
                    self.state.selected_asset_path = None;
                }
            }
            self.state.status = snap;
        }

        if let Some(motion) = self
            .bridge
            .shared()
            .camera_motion_since(&mut self.last_camera_rev)
        {
            self.state.scene_cam_pos = motion.position;
            self.state.scene_cam_euler = motion.euler_angles;
            self.state.scene_cam_pivot = motion.pivot;
            self.state.scene_fly_speed = motion.fly_speed;
            self.state.scene_marquee_rect = motion.marquee_active.then_some(motion.marquee_rect);
        }

        // 2. Sync Console directly from SharedState (zero JSON, exact monotonic seq checks for
        //    Error Pause, and avoid cloning 2000 entries when the Console tab is hidden).
        let latest_seq = self.bridge.shared().latest_console_seq();
        let prev_seq = self.state.console_last_seq;
        // Refresh O(1) console counts when sequence advances, or once pre-frame if non-empty
        // (to observe an external `console_clear`).
        if latest_seq != prev_seq || (scan_idle_console && self.state.console_counts.total > 0) {
            self.state.console_counts = self.bridge.shared().console_counts();
            self.state.status.console = self.state.console_counts.clone();
        }
        if latest_seq != prev_seq
            && self.state.console_error_pause
            && self.state.status.is_playing
            && !self.state.status.is_paused
            && matches!(
                self.bridge.shared().matches_console_since(
                    prev_seq,
                    Some(&[
                        unbound_mcp::ConsoleLevel::Error,
                        unbound_mcp::ConsoleLevel::Assert,
                        unbound_mcp::ConsoleLevel::Exception,
                    ]),
                    None,
                    false,
                ),
                Ok(Some(_))
            )
        {
            self.bridge.send_command(
                NativeGuiCommand::PlayPause,
                "Error Pause",
                RefreshFlags::NONE,
            );
        }

        let console_visible = self.layout.is_tab_visible(&EditorTab::Console);
        let cleared =
            self.state.console_counts.total == 0 && !self.state.console_entries.is_empty();
        if cleared {
            self.state.console_last_seq = latest_seq;
            self.state.console_entries.clear();
            self.console_loaded_full = console_visible;
        } else if console_visible && (latest_seq != prev_seq || !self.console_loaded_full) {
            self.state.console_last_seq = latest_seq;
            self.console_loaded_full = true;
            // Read the newest tail window so entries past #2,000 always appear in the Console.
            let total = self.bridge.shared().console_counts().total;
            let tail_offset = total.saturating_sub(2000);
            if let Ok(res) = self
                .bridge
                .shared()
                .console_read(None, None, false, tail_offset, 2000)
            {
                self.state.console_entries = res.entries;
            }
        } else if !console_visible && latest_seq != prev_seq {
            self.state.console_last_seq = latest_seq;
            self.console_loaded_full = false;
            // Fetch only the latest single entry for the bottom status bar preview.
            let tail_offset = self.state.console_counts.total.saturating_sub(1);
            if let Ok(res) = self
                .bridge
                .shared()
                .console_read(None, None, false, tail_offset, 1)
            {
                self.state.console_entries = res.entries;
            }
        }

        // 3. Drain completed typed native responses.
        let mut native_responses = std::mem::take(&mut self.native_response_scratch);
        native_responses.clear();
        self.bridge.drain_native_responses(&mut native_responses);
        if !native_responses.is_empty() {
            self.play_ui_cache_dirty = true;
        }
        for resp in native_responses.drain(..) {
            self.apply_native_response(resp);
        }
        self.native_response_scratch = native_responses;

        // 4. Refresh live bottom Status Bar background-task snapshot (zero per-frame allocs).
        self.refresh_status_background_progress();
    }

    fn refresh_status_background_progress(&mut self) {
        use std::fmt::Write as _;
        use unbound_mcp::SessionPhase;
        use unbound_runtime::prewarm::PrewarmPhase;

        let bg = &mut self.state.status_bg_progress;
        bg.active = false;
        bg.determinate = false;
        bg.fraction = 0.0;
        bg.prewarm_active = false;
        bg.prewarm_completed = 0;
        bg.prewarm_total = 0;
        bg.build_active = false;
        bg.phase_busy = self.state.status.phase.is_busy();
        bg.pending_shaders = unbound_app::render::async_shader_config::pending_count() as usize;
        bg.task_label.clear();
        bg.detail_label.clear();

        if let Some(handle) = self.prewarm_modal.handle() {
            let phase = handle.phase();
            if !matches!(
                phase,
                PrewarmPhase::Idle | PrewarmPhase::Done | PrewarmPhase::Cancelled
            ) && !handle.is_paused()
            {
                let completed = handle.completed.load(Ordering::Acquire);
                let total = handle.total.load(Ordering::Acquire);
                if phase == PrewarmPhase::Indexing || (total > 0 && completed < total) {
                    bg.prewarm_active = true;
                    bg.prewarm_completed = completed;
                    bg.prewarm_total = total;
                    bg.active = true;
                    if total > 0 {
                        bg.determinate = true;
                        bg.fraction =
                            ((completed.min(total)) as f32 / (total as f32)).clamp(0.0, 1.0);
                        let _ = write!(
                            &mut bg.task_label,
                            "Importing {}/{}",
                            completed.min(total),
                            total
                        );
                    } else {
                        bg.task_label.push_str(phase.label());
                    }
                    if let Ok(asset) = handle.current_asset.try_lock()
                        && !asset.is_empty()
                    {
                        bg.detail_label.push_str(&asset);
                    }
                }
            }
        }

        if let Some(job) = &self.state.build_job
            && job.result.is_none()
        {
            bg.build_active = true;
            if !bg.active {
                bg.active = true;
                let _ = write!(&mut bg.task_label, "Building {}...", job.platform);
                let _ = write!(
                    &mut bg.detail_label,
                    "Player build ({}) — {:.1}s elapsed",
                    job.platform,
                    job.elapsed.as_secs_f32()
                );
            }
        }

        if bg.phase_busy && !bg.active {
            bg.active = true;
            let text = match self.state.status.phase {
                SessionPhase::Compiling => "Compiling Scripts...",
                SessionPhase::ReloadingDomain => "Reloading Domain...",
                SessionPhase::EnteringPlay => "Entering Play Mode...",
                SessionPhase::ExitingPlay => "Exiting Play Mode...",
                SessionPhase::Starting => "Starting Editor...",
                _ => "Working...",
            };
            bg.task_label.push_str(text);
        }

        if bg.pending_shaders > 0 && !bg.active {
            bg.active = true;
            let _ = write!(&mut bg.task_label, "Shaders ({})", bg.pending_shaders);
            let _ = write!(
                &mut bg.detail_label,
                "Compiling {} async shader variant{}...",
                bg.pending_shaders,
                if bg.pending_shaders == 1 { "" } else { "s" }
            );
        }
    }

    pub(super) fn dispatch_bridge_requests(&mut self) {
        let now = Instant::now();

        // 4. Trigger dirty refreshes (strictly revision-driven + visibility-gated, routed over
        //    direct binary/native FFI with zero JSON-RPC polling).
        let live_dragging = self.state.active_live_drag.is_some();
        let mut_rev = self.bridge.mutation_revision();
        if mut_rev != self.state.last_seen_mutation_rev {
            self.state.last_seen_mutation_rev = mut_rev;
            self.state.hierarchy_dirty = true;
            self.hierarchy_force_immediate = true;
            if !live_dragging {
                self.state.inspector_dirty = true;
            }
            if self.layout.is_tab_visible(&EditorTab::Navigation) {
                self.bridge.request_native(NativeGuiRequest::NavMeshState);
            }
            if self.layout.is_tab_visible(&EditorTab::Lighting) {
                self.bridge.request_native(NativeGuiRequest::LightingState);
            }
            if self.layout.is_tab_visible(&EditorTab::LightExplorer) {
                self.bridge
                    .request_native(NativeGuiRequest::LightExplorerState);
            }
            if self.layout.is_tab_visible(&EditorTab::OcclusionCulling) {
                self.bridge.request_native(NativeGuiRequest::OcclusionState);
            }
        }
        let insp_rev = self.bridge.inspector_revision();
        if insp_rev != self.state.last_seen_inspector_rev {
            self.state.last_seen_inspector_rev = insp_rev;
            if !live_dragging {
                self.state.inspector_dirty = true;
            }
        }
        if self.was_viewport_dragging && !self.state.viewport_pointer_dragging {
            // Refresh Inspector transform immediately after a Scene View 3D gizmo drag release.
            self.state.inspector_dirty = true;
        }
        self.was_viewport_dragging = self.state.viewport_pointer_dragging;
        let asset_rev = self.bridge.asset_revision();
        if asset_rev != self.state.last_seen_asset_rev {
            self.state.last_seen_asset_rev = asset_rev;
            self.state.assets_dirty = true;
            if self
                .state
                .settings_page
                .as_ref()
                .is_some_and(|p| p.key == "scriptOrder")
            {
                self.state.settings_page = None;
            }
        }
        let hier_rev = self.bridge.hierarchy_revision();
        if hier_rev != self.state.last_seen_hierarchy_rev {
            self.state.last_seen_hierarchy_rev = hier_rev;
            self.hierarchy_play_deferred = true;
            if !self.state.status.is_playing {
                self.state.hierarchy_dirty = true;
            }
        }

        // Hierarchy refresh: zero unconditional Play Mode timer; strictly revision-driven,
        // visibility-gated, in-flight guarded, and adaptively budgeted in Play Mode.
        let hier_visible = self.layout.is_tab_visible(&EditorTab::Hierarchy);
        let inspector_visible = self.layout.is_tab_visible(&EditorTab::Inspector);
        let needs_initial_hierarchy = self.state.scenes.is_empty();
        if self.state.hierarchy_dirty {
            self.hierarchy_force_immediate = true;
        }
        if !self.hierarchy_in_flight {
            let should_fetch_hierarchy =
                if self.state.status.is_playing && !self.state.status.is_paused {
                    if !hier_visible && !needs_initial_hierarchy {
                        false
                    } else if self.hierarchy_force_immediate {
                        true
                    } else if self.hierarchy_play_deferred {
                        self.last_hierarchy_completed.elapsed()
                            >= play_hierarchy_cooldown(self.last_hierarchy_duration)
                    } else {
                        false
                    }
                } else {
                    (self.state.hierarchy_dirty
                        || self.hierarchy_play_deferred
                        || needs_initial_hierarchy)
                        && (hier_visible || inspector_visible || needs_initial_hierarchy)
                };
            if should_fetch_hierarchy {
                self.state.hierarchy_dirty = false;
                self.hierarchy_play_deferred = false;
                self.hierarchy_force_immediate = false;
                self.hierarchy_in_flight = true;
                self.state.last_play_refresh = now;
                self.bridge.request_native(NativeGuiRequest::Hierarchy);
            }
        }

        if self.state.assets_dirty && !self.assets_in_flight {
            self.state.assets_dirty = false;
            self.assets_in_flight = true;
            // `limit: 0` requests all project assets without truncating large projects at 5,000.
            self.bridge
                .request_native(NativeGuiRequest::AssetList { limit: 0 });
        }

        self.refresh_changed_editors();
        if self.state.settings_dirty {
            self.state.settings_dirty = false;
            self.state.settings_page = None;
            self.bridge.request_native(NativeGuiRequest::TagsLayers);
            self.bridge.request_native(NativeGuiRequest::RenderSettings);
            self.bridge
                .request_native(NativeGuiRequest::PhysicsSettings);
            self.bridge.request_native(NativeGuiRequest::BuildSettings);
            self.bridge
                .request_native(NativeGuiRequest::QualitySettings);
            self.bridge.request_native(NativeGuiRequest::PlayerSettings);
            self.bridge.request_native(NativeGuiRequest::PackagesList);
        }

        if self.state.dynamic_menus_dirty {
            self.state.dynamic_menus_dirty = false;
            self.bridge.request_native(NativeGuiRequest::MenuList {
                include_disabled: true,
            });
        }

        // In Play Mode, refresh only the single currently selected GameObject in the Inspector
        // at a sensible throttled cadence when the Inspector panel is visible (never cascading
        // full-scene hierarchy dumps).
        if self.state.status.is_playing
            && !self.state.status.is_paused
            && inspector_visible
            && !live_dragging
            && !self.inspector_in_flight
            && self.state.effective_inspected_go_id().is_some()
            && self.state.last_play_inspector_refresh.elapsed() >= Duration::from_millis(250)
        {
            self.state.last_play_inspector_refresh = now;
            self.state.inspector_dirty = true;
        }

        if (!self.state.inspected_custom_gui.is_empty()
            || self.state.inspected_asset_custom_gui.is_some())
            && inspector_visible
            && self.state.inspector_body_width >= 120.0
            && (self.state.inspector_body_width - self.state.last_inspector_custom_gui_width).abs()
                >= 2.0
        {
            self.request_custom_inspector_gui_refresh(false);
        }

        // Tick active UI Toolkit custom inspectors (for scheduled PeriodicRun / conditional
        // visibility / validation updaters) at a light cadence ONLY while visible and idle,
        // without triggering a full component/asset/preview refresh.
        let has_uitk_inspector = self.state.inspected_custom_gui.values().any(|s| {
            s.has_custom_editor
                && s.commands
                    .first()
                    .is_some_and(|c| c.id == "__uitk_inspector__")
        }) || self.state.inspected_asset_custom_gui.as_ref().is_some_and(
            |(_, s)| {
                s.has_custom_editor
                    && s.commands
                        .first()
                        .is_some_and(|c| c.id == "__uitk_inspector__")
            },
        );
        if has_uitk_inspector
            && inspector_visible
            && !live_dragging
            && !self.inspector_in_flight
            && !self.ctx.egui_wants_keyboard_input()
            && self.state.last_uitk_inspector_poll.elapsed() >= Duration::from_millis(150)
        {
            self.state.last_uitk_inspector_poll = now;
            self.request_custom_inspector_gui_refresh(true);
        }

        if self.state.inspector_dirty && inspector_visible && !self.inspector_in_flight {
            self.state.inspector_dirty = false;
            self.request_inspector_refresh();
        }

        // Poll custom EditorWindows over direct binary FFI ONLY when at least one custom
        // EditorWindow is open (zero FFI calls when none exist).
        if (self.bridge.has_custom_windows() || !self.state.custom_windows.is_empty())
            && !self.custom_windows_in_flight
            && self.state.last_custom_window_poll.elapsed() >= Duration::from_millis(250)
        {
            self.state.last_custom_window_poll = now;
            self.custom_windows_in_flight = true;
            self.bridge
                .request_native(NativeGuiRequest::CustomWindowsList);
        }

        // Poll runtime stats over fixed-struct binary FFI at 4 Hz ONLY when a consuming panel
        // is actually visible and active (in main OR any popped-out secondary OS window).
        let profiler_visible = self.layout.is_tab_visible(&EditorTab::Profiler);
        let frame_debugger_visible = self.layout.is_tab_visible(&EditorTab::FrameDebugger);
        let audio_mixer_visible = self.layout.is_tab_visible(&EditorTab::AudioMixer);
        let physics_debugger_visible = self.layout.is_tab_visible(&EditorTab::PhysicsDebugger);
        let animation_visible = self.layout.is_tab_visible(&EditorTab::Animation);

        let want_profiler_detailed =
            profiler_visible && self.state.profiler_recording && self.state.profiler_deep_profile;
        if want_profiler_detailed != self.last_profiler_detailed_synced {
            self.last_profiler_detailed_synced = want_profiler_detailed;
            self.bridge.send_command(
                NativeGuiCommand::EditorCameraSet {
                    patch: Box::new(EditorCameraPatch {
                        profiler_detailed_timing: Some(want_profiler_detailed),
                        ..Default::default()
                    }),
                },
                "Sync Profiler Timing",
                RefreshFlags::NONE,
            );
        }

        // Frame Debugger zero-overhead gate: enable native renderer capture ONLY while visible & enabled.
        let fd_active = frame_debugger_visible && self.state.frame_debugger_enabled;
        unbound_runtime::frame_debugger::set_enabled(fd_active);
        if fd_active {
            unbound_runtime::frame_debugger::set_target_mode(self.state.frame_debugger_target_mode);
            unbound_runtime::frame_debugger::set_step_limit(self.state.frame_debugger_step_limit);
            let prefer_scene = match self.state.frame_debugger_target_mode {
                1 => Some(true),
                2 => Some(false),
                _ => None,
            };
            if let Some(snap) = unbound_runtime::frame_debugger::latest_snapshot(prefer_scene) {
                if self.state.frame_debugger_step_limit > snap.total_draws && snap.total_draws > 0 {
                    self.state.frame_debugger_step_limit = snap.total_draws;
                    unbound_runtime::frame_debugger::set_step_limit(snap.total_draws);
                }
                self.state.frame_debugger_snapshot = Some(snap);
            }
        } else {
            unbound_runtime::frame_debugger::set_step_limit(0);
        }

        // Audio Mixer zero-overhead gate: enable native VU peak metering & poll at 10 Hz only while visible.
        unbound_runtime::state::set_audio_meter_enabled(audio_mixer_visible);
        if audio_mixer_visible
            && !self.audio_mixer_in_flight
            && self.last_audio_mixer_poll.elapsed() >= Duration::from_millis(100)
        {
            self.last_audio_mixer_poll = now;
            self.audio_mixer_in_flight = true;
            self.bridge
                .request_native(NativeGuiRequest::AudioMixerState);
        }

        // Physics Debugger zero-overhead gate: poll 3D/2D live stats at 4 Hz only while visible.
        if physics_debugger_visible
            && !self.physics_debug_in_flight
            && self.last_physics_debug_poll.elapsed() >= Duration::from_millis(250)
        {
            self.last_physics_debug_poll = now;
            self.physics_debug_in_flight = true;
            self.bridge
                .request_native(NativeGuiRequest::PhysicsDebugStats);
        }

        // Cleanly exit live Animation pose preview if the Animation tab closes or Play Mode starts.
        if (!animation_visible || self.state.status.is_playing)
            && self.state.animation_preview_active
        {
            self.state.animation_preview_active = false;
            self.state.animation_playing = false;
            self.bridge.send_command(
                NativeGuiCommand::AnimationPreviewSample {
                    go_id: String::new(),
                    clip_path: String::new(),
                    time: 0.0,
                    active: false,
                },
                "Stop Animation Preview",
                RefreshFlags::NONE,
            );
        }

        let want_runtime_stats = (self.state.profiler_recording && profiler_visible)
            || (self.state.game_show_stats && self.layout.is_tab_visible(&EditorTab::Game))
            || fd_active;
        if want_runtime_stats
            && !self.runtime_stats_in_flight
            && self.last_runtime_stats_poll.elapsed() >= Duration::from_millis(250)
        {
            self.last_runtime_stats_poll = now;
            self.runtime_stats_in_flight = true;
            self.bridge.request_native(NativeGuiRequest::RuntimeStats);
        }

        // Sync native overlay shortcut ownership once on startup, plus Scene/Game dual-viewport
        // flags and pixel dimensions whenever dock visibility or panel sizes change.
        let scene_tab_visible = self.layout.is_tab_visible(&EditorTab::Scene);
        let game_tab_visible = self.layout.is_tab_visible(&EditorTab::Game);
        let both_visible = !self.state.status.is_playing && scene_tab_visible && game_tab_visible;
        let want_scene_in_play = self.state.status.is_playing && scene_tab_visible;
        let viewport_mode_changed = !self.state.status.is_playing
            && self.state.active_viewport_kind != self.last_scene_window_mode;
        let ctx_ppp = self.ctx.pixels_per_point();
        let ppp = if ctx_ppp.is_finite() && ctx_ppp > 0.0 {
            ctx_ppp
        } else {
            1.0
        };
        let game_vp_px = self
            .state
            .game_viewport_rect
            .map(|r| self.game_viewport_size_px(r, ppp))
            .unwrap_or((0, 0));
        let scene_vp_px = self
            .state
            .scene_viewport_rect
            .map(|r| compute_viewport_routing_rect(r, ppp).1)
            .unwrap_or((0, 0));
        let viewport_size_changed = game_vp_px != self.last_synced_game_viewport_size
            || scene_vp_px != self.last_synced_scene_viewport_size;
        if !self.native_shortcuts_synced
            || both_visible != self.last_render_both_viewports
            || want_scene_in_play != self.last_render_scene_in_play
            || viewport_mode_changed
            || viewport_size_changed
        {
            self.native_shortcuts_synced = true;
            self.last_render_both_viewports = both_visible;
            self.last_render_scene_in_play = want_scene_in_play;
            self.last_scene_window_mode = self.state.active_viewport_kind;
            self.last_synced_game_viewport_size = game_vp_px;
            self.last_synced_scene_viewport_size = scene_vp_px;
            let mode = match self.state.active_viewport_kind {
                ActiveViewportKind::Scene => 0u8,
                ActiveViewportKind::Game => 1u8,
            };
            self.bridge.send_command(
                NativeGuiCommand::EditorCameraSet {
                    patch: Box::new(EditorCameraPatch {
                        native_overlay_owns_shortcuts: Some(true),
                        viewport_mode: Some(mode),
                        render_both_viewports: Some(both_visible),
                        render_scene_in_play_mode: Some(want_scene_in_play),
                        game_viewport_width: Some(game_vp_px.0 as i32),
                        game_viewport_height: Some(game_vp_px.1 as i32),
                        scene_viewport_width: Some(scene_vp_px.0 as i32),
                        scene_viewport_height: Some(scene_vp_px.1 as i32),
                        ..Default::default()
                    }),
                },
                "Sync Viewport",
                RefreshFlags::NONE,
            );
        }

        // Pump on-demand GPU Asset Preview & live Audio Preview playhead only while the
        // previewed asset is still the active selection in an open Inspector.
        let preview_active = self.layout.is_tab_visible(&EditorTab::Inspector)
            && self.state.asset_preview.expanded
            && !self.state.asset_preview.asset_path.is_empty()
            && self.state.selected_asset_path.as_deref()
                == Some(self.state.asset_preview.asset_path.as_str());
        if preview_active {
            if self.state.asset_preview.dirty {
                self.state.asset_preview.dirty = false;
                let pv = &self.state.asset_preview;
                let (w, h) = pv.last_requested_size;
                self.bridge
                    .request_native(NativeGuiRequest::AssetPreviewUpdate {
                        path: pv.asset_path.clone(),
                        width: w.clamp(128, 768),
                        height: h.clamp(128, 768),
                        yaw: pv.orbit_yaw,
                        pitch: pv.orbit_pitch,
                        zoom: pv.zoom,
                        primitive_shape: pv.primitive_shape,
                        light_enabled: pv.light_enabled,
                        wireframe: pv.wireframe,
                    });
            }
            if self.state.asset_preview.audio_playback.is_playing
                && Instant::now().duration_since(self.state.asset_preview.last_audio_poll)
                    >= Duration::from_millis(50)
            {
                self.state.asset_preview.last_audio_poll = Instant::now();
                self.bridge
                    .request_native(NativeGuiRequest::AudioPreviewPlayStop {
                        action: 0,
                        path: None,
                        looping: self.state.asset_preview.audio_playback.looping,
                    });
            }
        } else if self.state.asset_preview.audio_playback.is_playing {
            self.state.asset_preview.audio_playback.is_playing = false;
            self.state.asset_preview.audio_playback.is_paused = false;
            self.bridge
                .request_native(NativeGuiRequest::AudioPreviewPlayStop {
                    action: 2,
                    path: None,
                    looping: false,
                });
        }

        // Budgeted Project Browser GPU thumbnail requests (at most per_frame_budget/frame,
        // only while the Project tab is visible so idle/hidden tabs do zero work).
        if self.layout.is_tab_visible(&EditorTab::Project) {
            let thumb_size = self.state.project_thumbnails.thumbnail_size();
            for req in self.state.project_thumbnails.take_requests() {
                self.bridge
                    .request_native(NativeGuiRequest::AssetThumbnailRender {
                        path: req.path,
                        sub_asset_id: req.sub_asset_id,
                        size: thumb_size,
                        epoch: req.epoch,
                    });
            }
        }
    }

    pub(super) fn refresh_changed_editors(&mut self) {
        let (settings, animator) = self.bridge.take_editor_changes();
        self.state.settings_dirty |= settings;
        let path = &self.state.animator_controller_path;
        if animator && !path.is_empty() && !self.state.animator_controller_raw.is_null() {
            self.bridge
                .request_native(NativeGuiRequest::AnimatorControllerInspect { path: path.clone() });
        }
    }

    fn request_custom_inspector_gui_refresh(&mut self, only_uitk: bool) {
        let view_width = self.state.inspector_body_width.max(120.0);
        self.state.last_inspector_custom_gui_width = view_width;
        if self.state.inspector_debug_mode {
            return;
        }

        let inspected_ids = self.state.effective_inspected_go_ids();
        if let Some(go_id) = inspected_ids.first().cloned() {
            let nodes: Vec<_> = inspected_ids
                .iter()
                .filter_map(|id| {
                    self.state
                        .find_gameobject(id)
                        .map(GameObjectNode::clone_shallow)
                })
                .collect();
            if !nodes.is_empty() {
                let shared_comps =
                    crate::panels::inspector::collect_shared_component_groups(&nodes);
                for group in shared_comps {
                    let comp = group.primary;
                    let Some(stream) = self.state.inspected_custom_gui.get(&comp.id) else {
                        continue;
                    };
                    if !stream.has_custom_editor {
                        continue;
                    }
                    if only_uitk
                        && !stream
                            .commands
                            .first()
                            .is_some_and(|c| c.id == "__uitk_inspector__")
                    {
                        continue;
                    }
                    let mut comp_inst_ids = Vec::with_capacity(group.comp_ids.len());
                    for cid in &group.comp_ids {
                        if let Some(iid) = parse_instance_id_from_handle(cid) {
                            comp_inst_ids.push(iid);
                        }
                    }
                    if let Some(&first_cid) = comp_inst_ids.first() {
                        self.bridge
                            .request_native(NativeGuiRequest::InspectorCustomGui {
                                go_id: go_id.clone(),
                                comp_id: comp.id.clone(),
                                instance_id: first_cid,
                                extra_instance_ids: comp_inst_ids[1..].to_vec(),
                                view_width,
                            });
                    }
                }
            }
        } else if let Some((path, stream)) = self.state.inspected_asset_custom_gui.as_ref()
            && stream.has_custom_editor
            && (!only_uitk
                || stream
                    .commands
                    .first()
                    .is_some_and(|c| c.id == "__uitk_inspector__"))
            && let Some(inst_id) = self
                .state
                .inspected_importer_draft
                .as_ref()
                .map(|d| d.main_asset_instance_id)
                .filter(|&id| id != 0)
        {
            self.bridge
                .request_native(NativeGuiRequest::AssetCustomGui {
                    path: path.clone(),
                    instance_id: inst_id,
                    view_width,
                });
        }
    }

    fn request_inspector_refresh(&mut self) {
        let inspected_ids = self.state.effective_inspected_go_ids();
        if let Some(go_id) = inspected_ids.first().cloned() {
            let mut go_inst_ids = Vec::with_capacity(inspected_ids.len());
            for id in &inspected_ids {
                if let Some(iid) = parse_instance_id_from_handle(id) {
                    go_inst_ids.push(iid);
                }
            }
            if let Some(&first_iid) = go_inst_ids.first() {
                self.inspector_in_flight = true;
                self.bridge
                    .request_native(NativeGuiRequest::InspectorTransform {
                        go_id: go_id.clone(),
                        instance_id: first_iid,
                        extra_instance_ids: go_inst_ids[1..].to_vec(),
                    });
            }

            let nodes: Vec<_> = inspected_ids
                .iter()
                .filter_map(|id| {
                    self.state
                        .find_gameobject(id)
                        .map(GameObjectNode::clone_shallow)
                })
                .collect();
            let debug_mode = self.state.inspector_debug_mode;

            // Exit Edit Collider mode if the edited collider is no longer on any selected GO.
            if let Some(edit_cid) = self.state.editing_collider_comp_id.clone() {
                let still_selected = nodes
                    .iter()
                    .any(|n| n.components.iter().any(|c| c.id == edit_cid));
                if !still_selected {
                    self.state.editing_collider_comp_id = None;
                    self.bridge.send_command(
                        NativeGuiCommand::ColliderEditSet { comp_id: None },
                        "Exit Edit Collider",
                        RefreshFlags::NONE,
                    );
                }
            }

            if let Some(primary) = nodes.first() {
                if nodes.len() == 1 && primary.is_prefab_instance && !self.state.status.is_playing {
                    self.bridge
                        .request_native(NativeGuiRequest::PrefabOverrides {
                            go_id: go_id.clone(),
                        });
                } else {
                    self.state.inspected_prefab_overrides = None;
                }

                // Match shared components across all selected GameObjects (by type & occurrence).
                let shared_comps =
                    crate::panels::inspector::collect_shared_component_groups(&nodes);
                for group in shared_comps {
                    let comp = group.primary;
                    if comp.short_name == "Transform" && !debug_mode {
                        continue;
                    }
                    let mut comp_inst_ids = Vec::with_capacity(group.comp_ids.len());
                    for cid in &group.comp_ids {
                        if let Some(iid) = parse_instance_id_from_handle(cid) {
                            comp_inst_ids.push(iid);
                        }
                    }
                    if let Some(&first_cid) = comp_inst_ids.first() {
                        self.bridge
                            .request_native(NativeGuiRequest::InspectorProps {
                                go_id: go_id.clone(),
                                comp_id: comp.id.clone(),
                                instance_id: first_cid,
                                extra_instance_ids: comp_inst_ids[1..].to_vec(),
                                debug_mode,
                            });
                        if !debug_mode {
                            let view_width = self.state.inspector_body_width.max(120.0);
                            self.state.last_inspector_custom_gui_width = view_width;
                            self.bridge
                                .request_native(NativeGuiRequest::InspectorCustomGui {
                                    go_id: go_id.clone(),
                                    comp_id: comp.id.clone(),
                                    instance_id: first_cid,
                                    extra_instance_ids: comp_inst_ids[1..].to_vec(),
                                    view_width,
                                });
                        } else {
                            self.state.inspected_custom_gui.remove(&comp.id);
                        }
                    }
                }
            }
            for mat_path in &self.state.inspector_expanded_materials {
                self.bridge.request_native(NativeGuiRequest::ImporterGet {
                    path: mat_path.clone(),
                });
                self.bridge
                    .request_native(NativeGuiRequest::MaterialProperties {
                        path: mat_path.clone(),
                    });
            }
            if !self.state.inspector_expanded_materials.is_empty()
                && self.state.shader_catalog.is_empty()
            {
                self.bridge.request_native(NativeGuiRequest::ShaderListGet);
            }
        } else if let Some(asset_path) = self.state.selected_asset_path.clone() {
            let switched = self.state.inspected_asset_path.as_deref() != Some(asset_path.as_str());
            if switched {
                if self.state.asset_preview.audio_playback.is_playing {
                    self.state.asset_preview.audio_playback.is_playing = false;
                    self.state.asset_preview.audio_playback.is_paused = false;
                    self.bridge
                        .request_native(NativeGuiRequest::AudioPreviewPlayStop {
                            action: 2,
                            path: None,
                            looping: false,
                        });
                }
                self.state.inspected_asset_path = Some(asset_path.clone());
                self.state.inspected_asset_info = None;
                self.state.inspected_asset_props.clear();
                self.state.inspected_importer_clean = None;
                self.state.inspected_importer_draft = None;
                self.state.inspected_importer_error = None;
                self.state.inspected_asset_custom_gui = None;
                self.state.inspected_material_use_shader_gui = false;
                self.state.shader_picker_open = false;
                self.state.asset_preview.select_asset(&asset_path);
            } else {
                self.state.asset_preview.dirty = true;
            }
            self.bridge.request_native(NativeGuiRequest::AssetInfo {
                path: asset_path.clone(),
            });
            if !crate::panels::asset_inspectors::is_importer_dirty(&self.state, &asset_path) {
                self.bridge.request_native(NativeGuiRequest::ImporterGet {
                    path: asset_path.clone(),
                });
            }
            self.bridge
                .request_native(NativeGuiRequest::AssetProperties {
                    path: asset_path.clone(),
                });
            let lower = asset_path.to_ascii_lowercase();
            if lower.ends_with(".mat") && self.state.shader_catalog.is_empty() {
                self.bridge.request_native(NativeGuiRequest::ShaderListGet);
            }
            if lower.ends_with(".wav")
                || lower.ends_with(".ogg")
                || lower.ends_with(".mp3")
                || lower.ends_with(".aif")
                || lower.ends_with(".aiff")
                || lower.ends_with(".flac")
            {
                self.bridge
                    .request_native(NativeGuiRequest::AudioPreviewWaveform {
                        path: asset_path,
                        bins: 256,
                    });
            }
        }
    }
}
