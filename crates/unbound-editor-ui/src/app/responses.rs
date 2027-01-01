use super::EditorApp;
use crate::{
    bridge::{NativeGuiCommand, NativeGuiRequest, NativeGuiResponse, RefreshFlags},
    imgui_stream::GuiStreamSnapshot,
    layout::EditorTab,
    panels,
    state::{
        AssetEntry, CustomWindowEntry, DynamicMenuItem, PrefabOverrideEntry, PrefabOverridesData,
        ProfilerSample, SerializedProp,
    },
};
use serde_json::Value;
use std::{collections::HashSet, sync::Arc, time::Instant};

impl EditorApp {
    pub(super) fn apply_native_response(&mut self, resp: NativeGuiResponse) {
        match resp {
            NativeGuiResponse::Hierarchy { scenes, elapsed } => {
                self.hierarchy_in_flight = false;
                self.last_hierarchy_completed = Instant::now();
                self.last_hierarchy_duration = elapsed;
                let was_empty = self.state.scenes.is_empty();
                self.state.search_cache = None;
                if let Some(first_scene) = scenes.first() {
                    self.state.hierarchy_stage_isolated = first_scene.is_stage_isolated;
                    self.state.hierarchy_visibility_enabled = first_scene.visibility_enabled;
                    self.state.hierarchy_picking_enabled = first_scene.picking_enabled;
                }
                self.state.scenes = scenes;
                self.state.rebuild_hierarchy_index();
                self.state.hierarchy_cache_version =
                    self.state.hierarchy_cache_version.wrapping_add(1);
                if was_empty {
                    if let Some(selected) = self.state.active_selection_id.clone() {
                        self.state.reveal_in_hierarchy(&selected);
                    }
                    if self.state.active_selection_id.is_none()
                        && self.state.selected_asset_path.is_none()
                        && let Some(first) = self.state.scenes.first().and_then(|s| s.roots.first())
                    {
                        self.state.active_selection_id = Some(first.id.clone());
                        self.state.selected_ids = vec![first.id.clone()];
                        self.bridge.send_command(
                            NativeGuiCommand::EditorSelectionSet {
                                clear: false,
                                ids: vec![first.id.clone()],
                                active_id: None,
                            },
                            "Select Initial Object",
                            RefreshFlags::new(false, true, false),
                        );
                    }
                }
                if self.state.active_live_drag.is_none()
                    && self.layout.is_tab_visible(&EditorTab::Inspector)
                    && (!self.state.status.is_playing || was_empty)
                {
                    self.state.inspector_dirty = true;
                }
            }
            NativeGuiResponse::AssetList { assets } => {
                self.assets_in_flight = false;
                self.state.search_cache = None;
                self.state.assets = assets;
                self.state.rebuild_asset_index();
                self.state.project_folder_children =
                    build_project_folder_children(&self.state.assets);
                self.state.assets_cache_version = self.state.assets_cache_version.wrapping_add(1);
                if self.state.animation_clip_path.is_empty()
                    && let Some(clip) = self.state.assets.iter().find(|a| a.path.ends_with(".anim"))
                {
                    self.state.animation_clip_path = clip.path.clone();
                }
                if self.state.animator_controller_path.is_empty()
                    && let Some(ctrl) = self
                        .state
                        .assets
                        .iter()
                        .find(|a| a.path.ends_with(".controller"))
                {
                    self.state.animator_controller_path = ctrl.path.clone();
                }
            }
            NativeGuiResponse::InspectorTransform { transform, .. } => {
                self.inspector_in_flight = false;
                if let Some(tf) = transform {
                    self.state.inspected_transform = Some(tf);
                }
            }
            NativeGuiResponse::InspectorProps {
                comp_id,
                props,
                meta,
                ..
            } => {
                self.state
                    .inspected_component_props
                    .insert(comp_id.clone(), props);
                self.state.inspected_component_meta.insert(comp_id, meta);
            }
            NativeGuiResponse::ComponentCatalog { generation, items } => {
                self.state.component_catalog = items;
                self.state.component_catalog_generation = generation;
            }
            NativeGuiResponse::FindReferencesInScene { label, matches } => {
                let count = matches.len();
                if count == 0 {
                    self.state
                        .toast(format!("No references to {label} found in scene"));
                    self.state.inspector_find_refs_results = None;
                } else {
                    self.state.toast(format!(
                        "Found {count} reference{} to {label} in scene",
                        if count == 1 { "" } else { "s" }
                    ));
                    if let Some(first) = matches.first() {
                        self.state.reveal_in_hierarchy(&first.id);
                    }
                    self.state.inspector_find_refs_results = Some((label, matches));
                }
            }
            NativeGuiResponse::MaterialProperties { path, props } => {
                self.state.inspector_material_props.insert(path, props);
            }
            NativeGuiResponse::InspectorCustomGui {
                comp_id, stream, ..
            } => {
                if stream.has_custom_editor {
                    self.state.inspected_custom_gui.insert(comp_id, stream);
                } else {
                    self.state.inspected_custom_gui.remove(&comp_id);
                }
            }
            NativeGuiResponse::CustomWindowsList { windows } => {
                self.custom_windows_in_flight = false;
                let mut live_ids = HashSet::with_capacity(windows.len());
                for item in windows {
                    live_ids.insert(item.window_id.clone());
                    let is_new = !self
                        .state
                        .custom_windows
                        .iter()
                        .any(|w| w.window_id == item.window_id);
                    if is_new {
                        self.state.custom_windows.push(CustomWindowEntry {
                            window_id: item.window_id.clone(),
                            type_name: item.type_name,
                            title: item.title.clone(),
                            stream: GuiStreamSnapshot::default(),
                            last_size: (0.0, 0.0),
                        });
                        self.layout.focus_or_open(EditorTab::CustomWindow {
                            window_id: item.window_id.clone(),
                            title: item.title,
                        });
                    }
                    if is_new || self.layout.is_custom_window_visible(&item.window_id) {
                        let (w, h) = self
                            .state
                            .custom_windows
                            .iter()
                            .find(|w| w.window_id == item.window_id)
                            .map(|w| w.last_size)
                            .filter(|(w, h)| *w >= 64.0 && *h >= 64.0)
                            .unwrap_or((840.0, 560.0));
                        self.bridge
                            .request_native(NativeGuiRequest::CustomWindowRender {
                                window_id: item.window_id,
                                instance_id: item.instance_id,
                                width: w,
                                height: h,
                            });
                    }
                }
                self.layout.prune_custom_windows(&live_ids);
                self.state
                    .custom_windows
                    .retain(|w| live_ids.contains(&w.window_id));
            }
            NativeGuiResponse::CustomWindowRender { window_id, stream } => {
                if let Some(entry) = self
                    .state
                    .custom_windows
                    .iter_mut()
                    .find(|w| w.window_id == window_id)
                {
                    if !stream.title.is_empty() {
                        entry.title = stream.title.clone();
                    }
                    entry.stream = stream;
                }
            }
            NativeGuiResponse::RuntimeStats { stats } => {
                self.runtime_stats_in_flight = false;
                let native = if self.state.native_game_stats.draw_calls > 0
                    || self.state.native_game_stats.render_passes > 0
                {
                    self.state.native_game_stats
                } else {
                    self.state.native_render_stats
                };
                let draw_calls = if native.draw_calls > 0 {
                    native.draw_calls
                } else {
                    stats.draw_calls
                };
                let set_pass_calls = if native.set_pass_calls > 0 {
                    native.set_pass_calls
                } else {
                    stats.set_pass_calls
                };
                let triangles = if native.triangles > 0 {
                    native.triangles
                } else {
                    stats.triangles
                };
                let batches = if native.batches > 0 {
                    native.batches
                } else if stats.batches > 0 {
                    stats.batches
                } else {
                    draw_calls
                };
                let vertices = if native.vertices > 0 {
                    native.vertices
                } else {
                    stats.vertices
                };
                if self.state.profiler_recording {
                    if self.state.profiler_history.len() >= panels::profiler::CAPACITY {
                        self.state.profiler_selected_idx = self
                            .state
                            .profiler_selected_idx
                            .map(|i| i.saturating_sub(1));
                        self.state.profiler_history.pop_front();
                    }
                    self.state.profiler_view.revision =
                        self.state.profiler_view.revision.wrapping_add(1);
                    self.state.profiler_history.push_back(ProfilerSample {
                        detailed: self.last_profiler_detailed_synced,
                        render_passes: native.render_passes,
                        shadow_passes: native.shadow_passes,
                        bodies: stats.rigidbody_count,
                        bodies_2d: stats.rigidbody2d_count,
                        active_sources: stats.active_audio_source_count,
                        playing_sources: stats.playing_audio_source_count,
                        collections: [stats.gc_gen0, stats.gc_gen1, stats.gc_gen2],
                        objects: stats.game_object_count,
                        cameras: stats.active_camera_count,
                        frame_count: stats.frame_count,
                        fps: self.state.fps_smoothed,
                        frame_ms: self.state.frame_ms_smoothed,
                        ui_ms: self.state.ui_ms_smoothed,
                        scripts_ms: stats.cpu_scripts_ms,
                        physics_ms: stats.cpu_physics_ms,
                        rendering_ms: stats.cpu_rendering_ms,
                        animation_ms: stats.cpu_animation_ms,
                        audio_ms: stats.cpu_audio_ms,
                        canvas_ui_ms: stats.cpu_ui_ms,
                        wait_ms: stats.cpu_wait_ms,
                        render_thread_ms: native.render_thread_ms,
                        draw_calls,
                        batches,
                        set_pass_calls,
                        triangles,
                        vertices,
                        memory_mb: stats.managed_heap_mb as f32,
                        native_memory_mb: stats.native_memory_mb as f32,
                        gc_reserved_mb: stats.gc_reserved_mb as f32,
                        gc_alloc_bytes: stats.gc_alloc_bytes_frame,
                    });
                }
                self.state.runtime_stats = stats;
            }
            NativeGuiResponse::TagsLayers { data } => self.state.tags_layers_raw = data,
            NativeGuiResponse::RenderSettings { data } => self.state.render_settings_raw = data,
            NativeGuiResponse::PhysicsSettings { data } => self.state.physics_settings_raw = data,
            NativeGuiResponse::BuildSettings { data } => self.state.build_settings_raw = data,
            NativeGuiResponse::QualitySettings { data } => self.state.quality_settings_raw = data,
            NativeGuiResponse::PlayerSettings { data } => self.state.player_settings_raw = data,
            NativeGuiResponse::ProjectSettingsPage { key, result } => {
                if let Some(page) = self.state.settings_page.as_mut()
                    && page.key == key
                {
                    page.data = Some(match result {
                        Err(e) => Err(e),
                        Ok(val) => {
                            if key == "editor" {
                                val.get("editor")
                                    .cloned()
                                    .ok_or_else(|| "Editor settings unavailable".to_string())
                            } else if key == "scriptOrder" {
                                let mut data = val;
                                if let Some(rows) = data.get_mut(key).and_then(Value::as_array_mut)
                                {
                                    rows.sort_by_key(|row| row["order"].as_i64());
                                    self.state.script_search.matches = None;
                                    Ok(data[key].take())
                                } else {
                                    Err("Script order unavailable".into())
                                }
                            } else if let Some(props) =
                                val.get("properties").and_then(Value::as_array)
                            {
                                let mut map = serde_json::Map::new();
                                for p in props {
                                    if let Some(path) = p["propertyPath"].as_str() {
                                        let value = if p["propertyType"] == "Float"
                                            && let Some(v) = p["value"].as_f64()
                                        {
                                            serde_json::Number::from_f64(v)
                                                .map(Value::Number)
                                                .unwrap_or(Value::Null)
                                        } else {
                                            p["value"].clone()
                                        };
                                        map.insert(path.to_string(), value);
                                    }
                                }
                                Ok(Value::Object(map))
                            } else {
                                Err(format!("No settings found for {key}"))
                            }
                        }
                    });
                }
            }
            NativeGuiResponse::ProjectSettingsWritten { key, data } => {
                if let Some(page) = self.state.settings_page.as_mut()
                    && page.key == key
                {
                    if key == "editor"
                        && let Some(editor) = data.get("editor").filter(|v| v.is_object())
                    {
                        page.data = Some(Ok(editor.clone()));
                    } else {
                        self.state.settings_page = None;
                    }
                }
            }
            NativeGuiResponse::PackagesList { data } => self.state.package_browser.update(&data),
            NativeGuiResponse::DynamicMenus { items } => {
                self.state.search_cache = None;
                self.state.dynamic_menus = items;
                self.state.dynamic_menus_by_root =
                    Arc::new(group_dynamic_menus_by_root(&self.state.dynamic_menus));
                self.state.recompile_shortcuts();
            }
            NativeGuiResponse::PrefabOverrides { overrides, .. } => {
                self.state.inspected_prefab_overrides = Some(overrides);
            }
            NativeGuiResponse::AssetInfo { path, info } => {
                if self.state.selected_asset_path.as_deref() == Some(path.as_str()) {
                    self.state.inspected_asset_info = Some(info);
                }
            }
            NativeGuiResponse::AssetProperties { path, props } => {
                if self.state.selected_asset_path.as_deref() == Some(path.as_str()) {
                    self.state.inspected_asset_props = props;
                }
            }
            NativeGuiResponse::ImporterData { path, result } => {
                if let Ok(ref data) = result
                    && matches!(
                        data.payload,
                        unbound_runtime::editor_gui_ubi1::NativeImporterPayload::Material(_)
                    )
                    && !self.state.inspector_material_dirty.contains(&path)
                {
                    self.state
                        .inspector_material_assets
                        .insert(path.clone(), data.clone());
                }
                if self.state.selected_asset_path.as_deref() == Some(path.as_str()) {
                    match result {
                        Ok(data) => {
                            let inst_id = data.main_asset_instance_id;
                            let request_custom_gui = inst_id != 0
                                && matches!(
                                    data.payload,
                                    unbound_runtime::editor_gui_ubi1::NativeImporterPayload::Material(_)
                                        | unbound_runtime::editor_gui_ubi1::NativeImporterPayload::Generic
                                );
                            self.state.inspected_importer_error = None;
                            self.state.inspected_importer_clean = Some(data.clone());
                            self.state.inspected_importer_draft = Some(data);
                            self.state.asset_preview.dirty = true;
                            if request_custom_gui {
                                let view_width = self.state.inspector_body_width.max(120.0);
                                self.state.last_inspector_custom_gui_width = view_width;
                                self.bridge
                                    .request_native(NativeGuiRequest::AssetCustomGui {
                                        path,
                                        instance_id: inst_id,
                                        view_width,
                                    });
                            }
                        }
                        Err(err) => {
                            self.state.inspected_importer_error = Some(err);
                        }
                    }
                }
            }
            NativeGuiResponse::AssetCustomGui { path, stream } => {
                if self.state.selected_asset_path.as_deref() == Some(path.as_str()) {
                    if stream.has_custom_editor {
                        self.state.inspected_asset_custom_gui = Some((path, stream));
                    } else {
                        self.state.inspected_asset_custom_gui = None;
                    }
                }
            }
            NativeGuiResponse::ShaderList { shaders } => {
                self.state.shader_catalog = shaders;
            }
            NativeGuiResponse::AssetPreviewUpdated { path, info } => {
                if self.state.asset_preview.asset_path == path {
                    let max_mip = info.mip_count.saturating_sub(1);
                    if self.state.asset_preview.mip_level > max_mip {
                        self.state.asset_preview.mip_level = max_mip;
                    }
                    self.state.asset_preview.info = info;
                }
            }
            NativeGuiResponse::AudioWaveform { waveform } => {
                if self.state.asset_preview.asset_path == waveform.path {
                    self.state.asset_preview.audio_waveform = Some(waveform);
                }
            }
            NativeGuiResponse::AudioPlayback { playback } => {
                self.state.asset_preview.audio_playback = playback;
            }
            NativeGuiResponse::AssetFind { query_id, results } => {
                if let Some(picker) = self.state.object_picker.as_mut()
                    && picker.query_id == query_id
                {
                    picker.results = results;
                }
            }
            NativeGuiResponse::AssetSubAssets { path, sub_assets } => {
                self.state.project_sub_assets_in_flight.remove(&path);
                self.state.project_sub_assets.insert(path, sub_assets);
            }
            NativeGuiResponse::AssetThumbnailRendered { result, epoch } => {
                let frame = self.frame_counter;
                self.state
                    .project_thumbnails
                    .on_render_response(result, epoch, frame);
            }
            NativeGuiResponse::AnimationClip { path, data } => {
                if path == self.state.animation_clip_path {
                    self.state.animation_selected_key = None;
                    self.state.animation_clip.refresh(path, &data);
                }
            }
            NativeGuiResponse::AnimatorController { path, data } => {
                if path == self.state.animator_controller_path {
                    self.state.animator_controller_raw = data;
                }
            }
            NativeGuiResponse::SceneValidate { report } => {
                self.state.validation_issues = report["issues"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(crate::panels::build_packages_validator::parse_validation_issue)
                    .collect();
                self.state.validation_report_raw = report;
            }
            NativeGuiResponse::NavMeshState { data } => {
                let active_tab = self.state.nav_state.active_tab;
                let static_only = self.state.nav_state.static_only;
                let collect_geometry = self.state.nav_state.collect_geometry;
                self.state.nav_agent_radius = data.agent_radius;
                self.state.nav_agent_height = data.agent_height;
                self.state.nav_max_slope = data.agent_slope;
                self.state.nav_step_height = data.agent_climb;
                self.state.nav_state = data;
                self.state.nav_state.active_tab = active_tab;
                self.state.nav_state.static_only = static_only;
                self.state.nav_state.collect_geometry = collect_geometry;
            }
            NativeGuiResponse::LightingState { data } => {
                let active_tab = self.state.lighting_state.active_tab;
                if data.last_bake_ms > 0.0 {
                    self.state.status_bg_progress.active = false;
                    self.state.toast(format!(
                        "Baked Lighting · {} lightmap(s), {} probes ({:.0} ms)",
                        data.lightmap_count, data.light_probe_count, data.last_bake_ms
                    ));
                }
                self.state.lighting_state = data;
                self.state.lighting_state.active_tab = active_tab;
            }
            NativeGuiResponse::LightExplorerState { data } => {
                self.state.light_explorer = data;
            }
            NativeGuiResponse::AudioMixerState { data } => {
                self.audio_mixer_in_flight = false;
                let sel_idx = self.state.audio_mixer_state.selected_mixer_idx;
                self.state.audio_mixer_state = data;
                if !self.state.audio_mixer_state.mixers.is_empty() {
                    self.state.audio_mixer_state.selected_mixer_idx =
                        sel_idx.min(self.state.audio_mixer_state.mixers.len() - 1);
                }
            }
            NativeGuiResponse::PhysicsDebugStats { data } => {
                self.physics_debug_in_flight = false;
                let active_tab = self.state.physics_debug.active_tab;
                let matrix_is_2d = self.state.physics_debug.matrix_is_2d;
                self.state.physics_debug = data;
                self.state.physics_debug.active_tab = active_tab;
                self.state.physics_debug.matrix_is_2d = matrix_is_2d;
            }
            NativeGuiResponse::OcclusionState { data } => {
                let active_tab = self.state.occlusion_state.active_tab;
                let show_cam = self.state.occlusion_state.show_camera_volumes;
                let show_vis = self.state.occlusion_state.show_visibility_lines;
                let show_port = self.state.occlusion_state.show_portals;
                let filter = self.state.occlusion_state.object_filter;
                self.state.occlusion_state = data;
                self.state.occlusion_state.active_tab = active_tab;
                self.state.occlusion_state.show_camera_volumes = show_cam;
                self.state.occlusion_state.show_visibility_lines = show_vis;
                self.state.occlusion_state.show_portals = show_port;
                self.state.occlusion_state.object_filter = filter;
            }
            NativeGuiResponse::Documents { queued, result } => {
                if matches!(queued.command, NativeGuiCommand::EditorExit { .. }) {
                    self.state.exit_in_flight = false;
                }
                // A partially completed save must also refresh the visible dirty flags.
                self.state.hierarchy_dirty = true;
                self.state.assets_dirty = true;
                self.state.inspector_dirty |= queued.refresh.inspector;
                match result {
                    Err(msg) => self.state.toast(format!("{}: {msg}", queued.label)),
                    Ok(docs) if !docs.is_empty() => {
                        self.state.document_prompt =
                            Some(crate::state::DocumentPrompt { queued, docs });
                    }
                    Ok(_) => match queued.command {
                        NativeGuiCommand::EditorExit { reopen_launcher } => {
                            self.state.reopen_launcher_requested = reopen_launcher;
                            self.state.quit_requested = true;
                        }
                        NativeGuiCommand::SceneSave { .. } => self.state.toast("Scene saved"),
                        NativeGuiCommand::SceneSaveAll => self.state.toast("All scenes saved"),
                        _ => {}
                    },
                }
            }
            NativeGuiResponse::CommandApplied {
                label,
                refresh,
                error,
            } => {
                if let Some(msg) = error {
                    self.state.toast(format!("{label}: {msg}"));
                } else {
                    if label == "Save Prefab" {
                        self.state.toast("Prefab saved");
                    }
                    if refresh.hierarchy {
                        self.state.hierarchy_dirty = true;
                    }
                    if refresh.inspector {
                        self.state.inspector_dirty = true;
                    }
                    if refresh.assets {
                        self.state.assets_dirty = true;
                        if let Some(sel) = self.state.selected_asset_path.clone() {
                            self.state.project_thumbnails.invalidate_path(&sel);
                            self.state.project_sub_assets.remove(&sel);
                            self.state.project_sub_assets_in_flight.remove(&sel);
                        }
                        if let Some(prefab_path) = self.state.status.prefab_stage_asset_path.clone()
                        {
                            self.state.project_thumbnails.invalidate_path(&prefab_path);
                            self.state.project_sub_assets.remove(&prefab_path);
                            self.state.project_sub_assets_in_flight.remove(&prefab_path);
                        }
                    } else if matches!(
                        label.as_str(),
                        "Set Material Shader"
                            | "Edit Material"
                            | "Set Material Property"
                            | "Apply Import Settings"
                            | "Save Prefab"
                    ) && let Some(sel) = self.state.selected_asset_path.clone()
                    {
                        self.state.project_thumbnails.invalidate_path(&sel);
                        self.state.project_sub_assets.remove(&sel);
                        self.state.project_sub_assets_in_flight.remove(&sel);
                    }
                }
            }
        }
    }
}

// ── JSON response parsers ────────────────────────────────────────────────────────────────────────

pub(super) fn parse_vec3(v: &Value, fallback: [f32; 3]) -> [f32; 3] {
    if let Some(obj) = v.as_object() {
        [
            obj.get("x")
                .and_then(|n| n.as_f64())
                .unwrap_or(fallback[0] as f64) as f32,
            obj.get("y")
                .and_then(|n| n.as_f64())
                .unwrap_or(fallback[1] as f64) as f32,
            obj.get("z")
                .and_then(|n| n.as_f64())
                .unwrap_or(fallback[2] as f64) as f32,
        ]
    } else if let Some(arr) = v.as_array()
        && arr.len() >= 3
    {
        [
            arr[0].as_f64().unwrap_or(fallback[0] as f64) as f32,
            arr[1].as_f64().unwrap_or(fallback[1] as f64) as f32,
            arr[2].as_f64().unwrap_or(fallback[2] as f64) as f32,
        ]
    } else {
        fallback
    }
}

pub fn parse_serialized_props(v: &Value) -> Vec<SerializedProp> {
    let Some(arr) = v.get("properties").and_then(|p| p.as_array()) else {
        return Vec::new();
    };
    arr.iter()
        .map(|p| SerializedProp {
            property_path: p
                .get("propertyPath")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .into(),
            name: p.get("name").and_then(|x| x.as_str()).unwrap_or("").into(),
            property_type: p
                .get("propertyType")
                .and_then(|x| x.as_str())
                .unwrap_or("Generic")
                .into(),
            type_name: p
                .get("typeName")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .into(),
            is_array: p.get("isArray").and_then(|x| x.as_bool()).unwrap_or(false),
            value: p.get("value").cloned().unwrap_or(Value::Null),
            ..Default::default()
        })
        .collect()
}

pub fn parse_prefab_overrides(go_id: String, v: &Value) -> PrefabOverridesData {
    let mut entries = Vec::new();
    let mut overridden_paths = HashSet::new();
    let prefab_asset_path = v
        .get("prefabAssetPath")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();

    if let Some(mods) = v.get("propertyModifications").and_then(|m| m.as_array()) {
        for m in mods {
            let prop_path = m
                .get("propertyPath")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string();
            overridden_paths.insert(prop_path.clone());
            entries.push(PrefabOverrideEntry {
                target_id: m
                    .get("targetId")
                    .or_else(|| m.get("instanceObjectId"))
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .into(),
                target_name: m
                    .get("targetName")
                    .or_else(|| m.get("targetType"))
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .into(),
                property_path: prop_path,
                value: m
                    .get("value")
                    .and_then(|val| {
                        val.as_str()
                            .map(str::to_string)
                            .or_else(|| Some(val.to_string()))
                    })
                    .unwrap_or_default(),
                asset_value: m
                    .get("assetValue")
                    .and_then(|val| val.as_str())
                    .unwrap_or("")
                    .to_string(),
                kind: "Property".into(),
            });
        }
    }
    if let Some(added) = v.get("addedComponents").and_then(|m| m.as_array()) {
        for c in added {
            entries.push(PrefabOverrideEntry {
                target_id: c
                    .get("id")
                    .or_else(|| c.get("componentId"))
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .into(),
                target_name: c
                    .get("type")
                    .and_then(|x| x.as_str())
                    .unwrap_or("Component")
                    .into(),
                property_path: String::new(),
                value: String::new(),
                asset_value: String::new(),
                kind: "Added Component".into(),
            });
        }
    }
    if let Some(removed) = v.get("removedComponents").and_then(|m| m.as_array()) {
        for c in removed {
            let full_type = c
                .get("assetComponentType")
                .and_then(|x| x.as_str())
                .unwrap_or("Component");
            let short_type = full_type.rsplit('.').next().unwrap_or(full_type);
            entries.push(PrefabOverrideEntry {
                target_id: c
                    .get("containingGameObjectId")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .into(),
                target_name: short_type.to_string(),
                property_path: format!("__removed_component:{full_type}"),
                value: c
                    .get("containingGameObjectPath")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .into(),
                asset_value: String::new(),
                kind: "Removed Component".into(),
            });
        }
    }
    if let Some(added_gos) = v.get("addedGameObjects").and_then(|m| m.as_array()) {
        for g in added_gos {
            entries.push(PrefabOverrideEntry {
                target_id: g
                    .get("gameObjectId")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .into(),
                target_name: g
                    .get("name")
                    .and_then(|x| x.as_str())
                    .unwrap_or("GameObject")
                    .into(),
                property_path: String::new(),
                value: g.get("path").and_then(|x| x.as_str()).unwrap_or("").into(),
                asset_value: String::new(),
                kind: "Added GameObject".into(),
            });
        }
    }
    let total_count = v
        .get("overrideCount")
        .and_then(|x| x.as_u64())
        .map(|n| n as usize)
        .unwrap_or(entries.len());

    PrefabOverridesData {
        go_id,
        prefab_asset_path,
        total_count,
        entries,
        overridden_paths,
    }
}

pub fn parse_assets(v: &Value) -> Vec<AssetEntry> {
    let Some(arr) = v.get("assets").and_then(|a| a.as_array()) else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|a| {
            let path = a.get("path").and_then(|x| x.as_str())?.to_string();
            let name = path.rsplit('/').next().unwrap_or(&path).to_string();
            let parent_folder = path
                .rsplit_once('/')
                .map(|(p, _)| p.to_string())
                .unwrap_or_default();
            let asset_type = a
                .get("type")
                .and_then(|x| x.as_str())
                .unwrap_or("Object")
                .to_string();
            let short_type = a
                .get("shortType")
                .and_then(|x| x.as_str())
                .map(str::to_string)
                .unwrap_or_else(|| asset_type.rsplit('.').next().unwrap_or(&asset_type).into());
            let labels = a
                .get("labels")
                .and_then(|x| x.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            Some(AssetEntry {
                path,
                name,
                guid: a.get("guid").and_then(|x| x.as_str()).unwrap_or("").into(),
                asset_type,
                short_type,
                is_folder: a.get("isFolder").and_then(|x| x.as_bool()).unwrap_or(false),
                has_sub_assets: a
                    .get("hasSubAssets")
                    .and_then(|x| x.as_bool())
                    .unwrap_or(false),
                parent_folder,
                labels,
            })
        })
        .collect()
}

fn group_dynamic_menus_by_root(
    items: &[DynamicMenuItem],
) -> std::collections::BTreeMap<String, Vec<DynamicMenuItem>> {
    let mut by_root: std::collections::BTreeMap<String, Vec<DynamicMenuItem>> =
        std::collections::BTreeMap::new();
    for item in items {
        if item.is_builtin {
            continue;
        }
        let trimmed = item.path.trim_start_matches('/');
        let Some((root, rest)) = trimmed.split_once('/') else {
            continue;
        };
        if root.eq_ignore_ascii_case("CONTEXT")
            || root.starts_with("internal:")
            || root.eq_ignore_ascii_case("internal")
            || rest.is_empty()
        {
            continue;
        }
        by_root
            .entry(root.to_string())
            .or_default()
            .push(item.clone());
    }
    by_root
}

pub(super) fn build_project_folder_children(
    assets: &[AssetEntry],
) -> std::collections::BTreeMap<String, Vec<String>> {
    let mut children: std::collections::BTreeMap<String, std::collections::BTreeSet<String>> =
        std::collections::BTreeMap::new();
    children.entry("Assets".into()).or_default();
    for asset in assets {
        let folder_path = if asset.is_folder {
            asset.path.as_str()
        } else {
            asset.parent_folder.as_str()
        };
        if folder_path.is_empty() {
            continue;
        }
        let mut cur = folder_path;
        loop {
            children.entry(cur.to_string()).or_default();
            if let Some((parent, _)) = cur.rsplit_once('/') {
                children
                    .entry(parent.to_string())
                    .or_default()
                    .insert(cur.to_string());
                cur = parent;
            } else {
                break;
            }
        }
    }
    children
        .into_iter()
        .map(|(k, v)| (k, v.into_iter().collect()))
        .collect()
}
