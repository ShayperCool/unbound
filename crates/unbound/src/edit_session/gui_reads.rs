use super::{
    EditSession,
    gui_commands::{encode_project_settings_get, exec_op_value},
    gui_parsers::{
        convert_gui_events_to_native, convert_native_gui_stream, convert_native_scene,
        empty_native_gui_response, parse_audio_mixer_state, parse_light_explorer_state,
        parse_lighting_state, parse_navmesh_state, parse_occlusion_state,
        parse_physics_debug_stats,
    },
};
use std::time::Instant;
use unbound_editor_ui::{
    CustomWindowMeta, NativeGuiRequest, NativeGuiResponse,
    app::{parse_assets, parse_prefab_overrides, parse_serialized_props},
    imgui_stream::GuiStreamSnapshot,
    state::{
        AssetEntry, ComponentCatalogItem, ComponentPropMeta, RuntimeStatsData, SceneReferenceMatch,
        SerializedProp, SubAssetEntry, TransformData,
    },
};
use unbound_runtime::editor_gui_ffi::{
    BinOpWriter, GuiOpCode, NativeAssetPreviewInfo, NativeAudioPlaybackState, NativeAudioWaveform,
    NativeOpResponse, NativeShaderInfo,
};

impl EditSession {
    /// Serves all queued Editor GUI panel reads directly over CoreCLR binary/native FFI
    /// (`Unbound.Host.EditorGuiNativeBridge`) with zero JSON serialization and zero `McpCommand`
    /// dispatch. Always emits a response per request so GUI in-flight guards never stall.
    pub(super) fn drain_native_gui_reads(&mut self) {
        let Some(bridge) = self.gui_bridge.clone() else {
            return;
        };
        while let Some(req) = bridge.pop_native_read() {
            let resp = self.exec_native_gui_read(req);
            bridge.push_native_response(resp);
        }
    }

    fn exec_native_gui_read(&self, req: NativeGuiRequest) -> NativeGuiResponse {
        let ffi = match self.game.editor_gui_ffi() {
            Ok(ffi) => ffi,
            Err(err) => {
                tracing::warn!("EditorGuiNativeBridge unavailable: {err:#}");
                return empty_native_gui_response(req);
            }
        };
        match req {
            NativeGuiRequest::Hierarchy => {
                let start = Instant::now();
                let scenes = match ffi.read_hierarchy() {
                    Ok(raw) => raw.into_iter().map(convert_native_scene).collect(),
                    Err(err) => {
                        tracing::warn!("native hierarchy read failed: {err:#}");
                        Vec::new()
                    }
                };
                NativeGuiResponse::Hierarchy {
                    scenes,
                    elapsed: start.elapsed(),
                }
            }
            NativeGuiRequest::AssetList { limit } => {
                let assets = match ffi.read_asset_list(limit.min(i32::MAX as usize) as i32) {
                    Ok(raw) => raw
                        .into_iter()
                        .map(|a| AssetEntry {
                            path: a.path,
                            name: a.name,
                            guid: a.guid,
                            asset_type: a.asset_type,
                            short_type: a.short_type,
                            is_folder: a.is_folder,
                            has_sub_assets: a.has_sub_assets,
                            parent_folder: a.parent_folder,
                            labels: a.labels,
                        })
                        .collect(),
                    Err(err) => {
                        tracing::warn!("native asset list read failed: {err:#}");
                        Vec::new()
                    }
                };
                NativeGuiResponse::AssetList { assets }
            }
            NativeGuiRequest::InspectorTransform {
                go_id,
                instance_id,
                extra_instance_ids,
            } => {
                let mut ids = Vec::with_capacity(1 + extra_instance_ids.len());
                ids.push(instance_id);
                ids.extend_from_slice(&extra_instance_ids);
                let transform = match ffi.read_multi_transform(&ids) {
                    Ok(Some(snap)) => {
                        let single = ffi.read_transform(instance_id).ok().flatten();
                        Some(TransformData {
                            go_id: go_id.clone(),
                            local_position: snap.local_position,
                            local_euler_angles: snap.local_euler_angles,
                            local_scale: snap.local_scale,
                            world_position: single
                                .map(|s| s.world_position)
                                .unwrap_or(snap.local_position),
                            world_euler_angles: single
                                .map(|s| s.world_euler_angles)
                                .unwrap_or(snap.local_euler_angles),
                            pos_mixed: snap.pos_mixed,
                            rot_mixed: snap.rot_mixed,
                            scale_mixed: snap.scale_mixed,
                            static_flags_and: snap.static_flags_and,
                            static_flags_or: snap.static_flags_or,
                            primary_local_file_id: snap.primary_local_file_id,
                            primary_instance_id: snap.primary_instance_id,
                            icon_preset_id: snap.icon_preset_id,
                        })
                    }
                    Ok(None) => None,
                    Err(err) => {
                        tracing::warn!("native multi-transform read failed: {err:#}");
                        None
                    }
                };
                NativeGuiResponse::InspectorTransform { go_id, transform }
            }
            NativeGuiRequest::InspectorProps {
                go_id,
                comp_id,
                instance_id,
                extra_instance_ids,
                debug_mode,
            } => {
                let mut ids = Vec::with_capacity(1 + extra_instance_ids.len());
                ids.push(instance_id);
                ids.extend_from_slice(&extra_instance_ids);
                let (props, meta) = match ffi.read_component_properties_multi(&ids, debug_mode) {
                    Ok(block) => {
                        let meta = ComponentPropMeta {
                            target_count: block.target_count,
                            primary_instance_id: block.primary_instance_id,
                            primary_local_file_id: block.primary_local_file_id,
                            is_debug_mode: block.is_debug_mode,
                        };
                        let props = block
                            .props
                            .into_iter()
                            .map(|p| SerializedProp {
                                property_path: p.property_path,
                                name: p.name,
                                property_type: p.property_type,
                                type_name: p.type_name,
                                is_array: p.is_array,
                                has_multiple_different_values: p.has_multiple_different_values,
                                is_hidden_in_inspector: p.is_hidden_in_inspector,
                                is_flags_enum: p.is_flags_enum,
                                is_serialize_reference: p.is_serialize_reference,
                                is_read_only: p.is_read_only,
                                is_delayed: p.is_delayed,
                                headers: p.headers,
                                space_height: p.space_height,
                                tooltip: p.tooltip,
                                range: p.range,
                                min_value: p.min_value,
                                text_area: p.text_area,
                                color_usage: p.color_usage,
                                formerly_serialized_as: p.formerly_serialized_as,
                                managed_ref_base_type: p.managed_ref_base_type,
                                managed_ref_current_type: p.managed_ref_current_type,
                                inspector_name: p.inspector_name,
                                value: p.value,
                            })
                            .collect();
                        (props, meta)
                    }
                    Err(err) => {
                        tracing::warn!("native property read failed: {err:#}");
                        (Vec::new(), ComponentPropMeta::default())
                    }
                };
                NativeGuiResponse::InspectorProps {
                    go_id,
                    comp_id,
                    props,
                    meta,
                }
            }
            NativeGuiRequest::ComponentCatalog => {
                let data = exec_op_value(&ffi, GuiOpCode::ComponentCatalogGet, &[]);
                let generation = data.get("generation").and_then(|v| v.as_u64()).unwrap_or(0);
                let items = data
                    .get("items")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|it| {
                                let type_name = it.get("typeName")?.as_str()?.to_string();
                                Some(ComponentCatalogItem {
                                    menu_path: it
                                        .get("menuPath")
                                        .and_then(|v| v.as_str())
                                        .unwrap_or(&type_name)
                                        .to_string(),
                                    category: it
                                        .get("category")
                                        .and_then(|v| v.as_str())
                                        .unwrap_or("Miscellaneous")
                                        .to_string(),
                                    display_name: it
                                        .get("displayName")
                                        .and_then(|v| v.as_str())
                                        .unwrap_or(&type_name)
                                        .to_string(),
                                    full_name: it
                                        .get("fullName")
                                        .and_then(|v| v.as_str())
                                        .unwrap_or(&type_name)
                                        .to_string(),
                                    type_name,
                                    is_script: it
                                        .get("isScript")
                                        .and_then(|v| v.as_bool())
                                        .unwrap_or(false),
                                    order: it.get("order").and_then(|v| v.as_i64()).unwrap_or(0)
                                        as i32,
                                })
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                NativeGuiResponse::ComponentCatalog { generation, items }
            }
            NativeGuiRequest::FindReferencesInScene { target_id, label } => {
                let mut w = BinOpWriter::new();
                w.write_str(&target_id);
                let data = exec_op_value(&ffi, GuiOpCode::FindReferencesInScene, &w.finish());
                let matches = data
                    .get("matches")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|m| {
                                Some(SceneReferenceMatch {
                                    id: m.get("id")?.as_str()?.to_string(),
                                    name: m
                                        .get("name")
                                        .and_then(|v| v.as_str())
                                        .unwrap_or("")
                                        .to_string(),
                                    path: m
                                        .get("path")
                                        .and_then(|v| v.as_str())
                                        .unwrap_or("")
                                        .to_string(),
                                    component_name: m
                                        .get("componentName")
                                        .and_then(|v| v.as_str())
                                        .unwrap_or("")
                                        .to_string(),
                                    property_path: m
                                        .get("propertyPath")
                                        .and_then(|v| v.as_str())
                                        .unwrap_or("")
                                        .to_string(),
                                })
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                NativeGuiResponse::FindReferencesInScene { label, matches }
            }
            NativeGuiRequest::MaterialProperties { path } => {
                let mut w = BinOpWriter::new();
                w.write_str(&path);
                let data = exec_op_value(&ffi, GuiOpCode::AssetPropertyGet, &w.finish());
                NativeGuiResponse::MaterialProperties {
                    path,
                    props: parse_serialized_props(&data),
                }
            }
            NativeGuiRequest::InspectorCustomGui {
                go_id,
                comp_id,
                instance_id,
                extra_instance_ids,
                view_width,
            } => {
                let mut ids = Vec::with_capacity(1 + extra_instance_ids.len());
                ids.push(instance_id);
                ids.extend(extra_instance_ids);
                let stream = match ffi.read_inspector_custom_gui(&ids, view_width) {
                    Ok(raw) => convert_native_gui_stream(raw),
                    Err(err) => {
                        tracing::warn!("native custom inspector read failed: {err:#}");
                        GuiStreamSnapshot::default()
                    }
                };
                NativeGuiResponse::InspectorCustomGui {
                    go_id,
                    comp_id,
                    stream,
                }
            }
            NativeGuiRequest::InspectorCustomGuiEvents {
                go_id,
                comp_id,
                instance_id,
                extra_instance_ids,
                view_width,
                events,
            } => {
                let mut ids = Vec::with_capacity(1 + extra_instance_ids.len());
                ids.push(instance_id);
                ids.extend(extra_instance_ids);
                let native_events = convert_gui_events_to_native(events);
                let stream = match ffi.dispatch_inspector_custom_gui_events(
                    &ids,
                    view_width,
                    &native_events,
                ) {
                    Ok(raw) => convert_native_gui_stream(raw),
                    Err(err) => {
                        tracing::warn!("native custom inspector event dispatch failed: {err:#}");
                        GuiStreamSnapshot::default()
                    }
                };
                NativeGuiResponse::InspectorCustomGui {
                    go_id,
                    comp_id,
                    stream,
                }
            }
            NativeGuiRequest::CustomWindowsList => {
                let windows = match ffi.read_custom_windows() {
                    Ok(raw) => raw
                        .into_iter()
                        .map(|w| CustomWindowMeta {
                            window_id: w.window_id,
                            instance_id: w.instance_id,
                            type_name: w.type_name,
                            title: w.title,
                        })
                        .collect(),
                    Err(err) => {
                        tracing::warn!("native custom windows read failed: {err:#}");
                        Vec::new()
                    }
                };
                NativeGuiResponse::CustomWindowsList { windows }
            }
            NativeGuiRequest::CustomWindowRender {
                window_id,
                instance_id,
                width,
                height,
            } => {
                let stream = match ffi.read_custom_window_render(instance_id, width, height) {
                    Ok(raw) => convert_native_gui_stream(raw),
                    Err(err) => {
                        tracing::warn!("native custom window render failed: {err:#}");
                        GuiStreamSnapshot::default()
                    }
                };
                NativeGuiResponse::CustomWindowRender { window_id, stream }
            }
            NativeGuiRequest::CustomWindowEvents {
                window_id,
                instance_id,
                width,
                height,
                events,
            } => {
                let native_events = convert_gui_events_to_native(events);
                let stream = match ffi.dispatch_custom_window_events(
                    instance_id,
                    width,
                    height,
                    &native_events,
                ) {
                    Ok(raw) => convert_native_gui_stream(raw),
                    Err(err) => {
                        tracing::warn!("native custom window event dispatch failed: {err:#}");
                        GuiStreamSnapshot::default()
                    }
                };
                NativeGuiResponse::CustomWindowRender { window_id, stream }
            }
            NativeGuiRequest::RuntimeStats => {
                let stats = match ffi.read_runtime_stats() {
                    Ok(s) => RuntimeStatsData {
                        draw_calls: s.draw_calls,
                        batches: s.batches,
                        set_pass_calls: s.set_pass_calls,
                        triangles: s.triangles,
                        vertices: s.vertices,
                        managed_heap_mb: s.managed_heap_mb,
                        fps: s.fps,
                        frame_time_ms: s.frame_time_ms,
                        delta_time_ms: s.delta_time_ms,
                        frame_count: s.frame_count,
                        gc_gen0: s.gc_gen0,
                        gc_gen1: s.gc_gen1,
                        gc_gen2: s.gc_gen2,
                        game_object_count: s.game_object_count,
                        active_camera_count: s.active_camera_count,
                        active_audio_source_count: s.active_audio_source_count,
                        playing_audio_source_count: s.playing_audio_source_count,
                        rigidbody_count: s.rigidbody_count,
                        rigidbody2d_count: s.rigidbody2d_count,
                        screen_width: s.screen_width,
                        screen_height: s.screen_height,
                        cpu_scripts_ms: s.cpu_scripts_ms,
                        cpu_physics_ms: s.cpu_physics_ms,
                        cpu_rendering_ms: s.cpu_rendering_ms,
                        cpu_animation_ms: s.cpu_animation_ms,
                        cpu_audio_ms: s.cpu_audio_ms,
                        cpu_ui_ms: s.cpu_ui_ms,
                        cpu_wait_ms: s.cpu_wait_ms,
                        gc_alloc_bytes_frame: s.gc_alloc_bytes_frame,
                        native_memory_mb: s.native_memory_mb,
                        gc_reserved_mb: s.gc_reserved_mb,
                    },
                    Err(err) => {
                        tracing::warn!("native runtime stats read failed: {err:#}");
                        RuntimeStatsData::default()
                    }
                };
                NativeGuiResponse::RuntimeStats { stats }
            }
            NativeGuiRequest::TagsLayers => {
                let data = exec_op_value(&ffi, GuiOpCode::TagsLayersGet, &[]);
                NativeGuiResponse::TagsLayers { data }
            }
            NativeGuiRequest::RenderSettings => {
                let data = exec_op_value(&ffi, GuiOpCode::RenderSettingsGet, &[]);
                NativeGuiResponse::RenderSettings { data }
            }
            NativeGuiRequest::PhysicsSettings => {
                let data = exec_op_value(&ffi, GuiOpCode::PhysicsSettingsGet, &[]);
                NativeGuiResponse::PhysicsSettings { data }
            }
            NativeGuiRequest::BuildSettings => {
                let data = exec_op_value(&ffi, GuiOpCode::BuildSettingsGet, &[]);
                NativeGuiResponse::BuildSettings { data }
            }
            NativeGuiRequest::QualitySettings => {
                let data = exec_op_value(&ffi, GuiOpCode::QualitySettingsGet, &[]);
                NativeGuiResponse::QualitySettings { data }
            }
            NativeGuiRequest::PlayerSettings => {
                let data = exec_op_value(&ffi, GuiOpCode::PlayerSettingsGet, &[]);
                NativeGuiResponse::PlayerSettings { data }
            }
            NativeGuiRequest::ProjectSettings {
                key,
                section,
                asset_name,
            } => {
                let payload = encode_project_settings_get(&section, asset_name.as_deref());
                let result = match ffi.execute_op(GuiOpCode::ProjectSettingsGet, &payload) {
                    Ok(NativeOpResponse::Ok(v)) => Ok(v),
                    Ok(NativeOpResponse::Err { message, .. }) => Err(message),
                    Err(err) => Err(format!("{err:#}")),
                };
                NativeGuiResponse::ProjectSettingsPage { key, result }
            }
            NativeGuiRequest::PackagesList => {
                let data = exec_op_value(&ffi, GuiOpCode::PackagesList, &[]);
                NativeGuiResponse::PackagesList { data }
            }
            NativeGuiRequest::MenuList { include_disabled } => {
                let items = match ffi.read_menu_list(include_disabled) {
                    Ok(native) => native
                        .into_iter()
                        .map(|m| {
                            let shortcut_display =
                                unbound_editor_ui::shortcuts::format_menu_shortcut_chord(
                                    m.shortcut_modifiers,
                                    m.shortcut_key,
                                );
                            unbound_editor_ui::state::DynamicMenuItem {
                                path: m.path,
                                display_label: m.display_label,
                                priority: m.priority,
                                enabled: m.enabled,
                                checked: m.checked,
                                is_builtin: m.is_builtin,
                                shortcut_modifiers: m.shortcut_modifiers,
                                shortcut_key: m.shortcut_key,
                                shortcut_display,
                            }
                        })
                        .collect(),
                    Err(_) => Vec::new(),
                };
                NativeGuiResponse::DynamicMenus { items }
            }
            NativeGuiRequest::PrefabOverrides { go_id } => {
                let mut w = BinOpWriter::new();
                w.write_str(&go_id);
                let data = exec_op_value(&ffi, GuiOpCode::PrefabOverridesGet, &w.finish());
                let overrides = parse_prefab_overrides(go_id.clone(), &data);
                NativeGuiResponse::PrefabOverrides { go_id, overrides }
            }
            NativeGuiRequest::AssetInfo { path } => {
                let mut w = BinOpWriter::new();
                w.write_str(&path);
                let info = exec_op_value(&ffi, GuiOpCode::AssetInfo, &w.finish());
                NativeGuiResponse::AssetInfo { path, info }
            }
            NativeGuiRequest::AssetProperties { path } => {
                let mut w = BinOpWriter::new();
                w.write_str(&path);
                let data = exec_op_value(&ffi, GuiOpCode::AssetPropertyGet, &w.finish());
                NativeGuiResponse::AssetProperties {
                    path,
                    props: parse_serialized_props(&data),
                }
            }
            NativeGuiRequest::ImporterGet { path } => {
                let result = ffi.read_importer(&path).map_err(|e| format!("{e:#}"));
                NativeGuiResponse::ImporterData { path, result }
            }
            NativeGuiRequest::AssetCustomGui {
                path,
                instance_id,
                view_width,
            } => {
                let ids = [instance_id];
                let stream = match ffi.read_inspector_custom_gui(&ids, view_width) {
                    Ok(raw) => convert_native_gui_stream(raw),
                    Err(err) => {
                        tracing::warn!("native asset custom inspector read failed: {err:#}");
                        GuiStreamSnapshot::default()
                    }
                };
                NativeGuiResponse::AssetCustomGui { path, stream }
            }
            NativeGuiRequest::AssetCustomGuiEvents {
                path,
                instance_id,
                view_width,
                events,
            } => {
                let ids = [instance_id];
                let native_events = convert_gui_events_to_native(events);
                let stream = match ffi.dispatch_inspector_custom_gui_events(
                    &ids,
                    view_width,
                    &native_events,
                ) {
                    Ok(raw) => convert_native_gui_stream(raw),
                    Err(err) => {
                        tracing::warn!("native asset custom inspector events failed: {err:#}");
                        GuiStreamSnapshot::default()
                    }
                };
                NativeGuiResponse::AssetCustomGui { path, stream }
            }
            NativeGuiRequest::ShaderListGet => {
                let data = exec_op_value(&ffi, GuiOpCode::ShaderListGet, &[]);
                let shaders = data
                    .get("shaders")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|item| {
                                Some(NativeShaderInfo {
                                    name: item.get("name")?.as_str()?.to_string(),
                                    supported: item
                                        .get("supported")
                                        .and_then(|b| b.as_bool())
                                        .unwrap_or(true),
                                    hidden: item
                                        .get("hidden")
                                        .and_then(|b| b.as_bool())
                                        .unwrap_or(false),
                                })
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                NativeGuiResponse::ShaderList { shaders }
            }
            NativeGuiRequest::AssetPreviewUpdate {
                path,
                width,
                height,
                yaw,
                pitch,
                zoom,
                primitive_shape,
                light_enabled,
                wireframe,
            } => {
                let mut w = BinOpWriter::new();
                w.write_str(&path)
                    .write_i32(width.clamp(64, 1024) as i32)
                    .write_i32(height.clamp(64, 1024) as i32)
                    .write_f32(yaw)
                    .write_f32(pitch)
                    .write_f32(zoom)
                    .write_i32(primitive_shape)
                    .write_bool(light_enabled)
                    .write_bool(wireframe);
                let data = exec_op_value(&ffi, GuiOpCode::AssetPreviewUpdate, &w.finish());
                let info = NativeAssetPreviewInfo {
                    kind: data
                        .get("kind")
                        .and_then(|v| v.as_str())
                        .unwrap_or("none")
                        .to_string(),
                    texture_handle: data
                        .get("textureHandle")
                        .and_then(|v| v.as_i64())
                        .map(|h| h as u64)
                        .unwrap_or(0),
                    width: data.get("width").and_then(|v| v.as_u64()).unwrap_or(0) as u32,
                    height: data.get("height").and_then(|v| v.as_u64()).unwrap_or(0) as u32,
                    mip_count: data.get("mipCount").and_then(|v| v.as_u64()).unwrap_or(1) as u32,
                    format_name: data
                        .get("formatName")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string(),
                    memory_bytes: data
                        .get("memoryBytes")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(0),
                    vertex_count: data
                        .get("vertexCount")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(0) as u32,
                    triangle_count: data
                        .get("triangleCount")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(0) as u32,
                    submesh_count: data
                        .get("submeshCount")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(0) as u32,
                    bounds_size: [
                        data.get("boundsX").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32,
                        data.get("boundsY").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32,
                        data.get("boundsZ").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32,
                    ],
                };
                NativeGuiResponse::AssetPreviewUpdated { path, info }
            }
            NativeGuiRequest::AudioPreviewWaveform { path, bins } => {
                let mut w = BinOpWriter::new();
                w.write_str(&path).write_i32(bins.clamp(32, 512) as i32);
                let data = exec_op_value(&ffi, GuiOpCode::AudioPreviewWaveform, &w.finish());
                let mins = data
                    .get("mins")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .map(|x| x.as_f64().unwrap_or(0.0) as f32)
                            .collect()
                    })
                    .unwrap_or_default();
                let maxs = data
                    .get("maxs")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .map(|x| x.as_f64().unwrap_or(0.0) as f32)
                            .collect()
                    })
                    .unwrap_or_default();
                let waveform = NativeAudioWaveform {
                    path: data
                        .get("path")
                        .and_then(|v| v.as_str())
                        .unwrap_or(&path)
                        .to_string(),
                    duration: data.get("duration").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32,
                    channels: data.get("channels").and_then(|v| v.as_i64()).unwrap_or(0) as i32,
                    frequency: data.get("frequency").and_then(|v| v.as_i64()).unwrap_or(0) as i32,
                    samples: data.get("samples").and_then(|v| v.as_i64()).unwrap_or(0) as i32,
                    load_type: data
                        .get("loadType")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string(),
                    file_size_bytes: data
                        .get("fileSizeBytes")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(0),
                    mins,
                    maxs,
                };
                NativeGuiResponse::AudioWaveform { waveform }
            }
            NativeGuiRequest::AudioPreviewPlayStop {
                action,
                path,
                looping,
            } => {
                let mut w = BinOpWriter::new();
                w.write_u8(action)
                    .write_opt_str(path.as_deref())
                    .write_bool(looping);
                let data = exec_op_value(&ffi, GuiOpCode::AudioPreviewPlayStop, &w.finish());
                let playback = NativeAudioPlaybackState {
                    path: data
                        .get("path")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string(),
                    is_playing: data
                        .get("isPlaying")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false),
                    is_paused: data
                        .get("isPaused")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false),
                    looping: data.get("loop").and_then(|v| v.as_bool()).unwrap_or(false),
                    time: data.get("time").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32,
                    duration: data.get("duration").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32,
                };
                NativeGuiResponse::AudioPlayback { playback }
            }
            NativeGuiRequest::AssetFind {
                query_id,
                query,
                asset_type,
                limit,
            } => {
                let mut w = BinOpWriter::new();
                w.write_opt_str(query.as_deref())
                    .write_opt_str(asset_type.as_deref())
                    .write_i32(limit.min(i32::MAX as usize) as i32);
                let data = exec_op_value(&ffi, GuiOpCode::AssetFind, &w.finish());
                NativeGuiResponse::AssetFind {
                    query_id,
                    results: parse_assets(&data),
                }
            }
            NativeGuiRequest::AssetSubAssetsGet { path } => {
                let mut w = BinOpWriter::new();
                w.write_str(&path);
                let data = exec_op_value(&ffi, GuiOpCode::AssetSubAssetsGet, &w.finish());
                let sub_assets = data
                    .get("subAssets")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .map(|item| SubAssetEntry {
                                name: item
                                    .get("name")
                                    .and_then(|x| x.as_str())
                                    .unwrap_or("")
                                    .to_string(),
                                type_name: item
                                    .get("typeName")
                                    .and_then(|x| x.as_str())
                                    .unwrap_or("")
                                    .to_string(),
                                short_type: item
                                    .get("shortType")
                                    .and_then(|x| x.as_str())
                                    .unwrap_or("")
                                    .to_string(),
                                instance_id: item
                                    .get("instanceId")
                                    .and_then(|x| x.as_i64())
                                    .unwrap_or(0)
                                    as i32,
                                local_file_id: item
                                    .get("localFileId")
                                    .and_then(|x| x.as_i64())
                                    .unwrap_or(0),
                                object_id: item
                                    .get("objectId")
                                    .and_then(|x| x.as_str())
                                    .unwrap_or("")
                                    .to_string(),
                                asset_path: item
                                    .get("assetPath")
                                    .and_then(|x| x.as_str())
                                    .unwrap_or(&path)
                                    .to_string(),
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                NativeGuiResponse::AssetSubAssets { path, sub_assets }
            }
            NativeGuiRequest::AssetThumbnailRender {
                path,
                sub_asset_id,
                size,
                epoch,
            } => {
                let mut w = BinOpWriter::new();
                w.write_str(&path)
                    .write_i32(sub_asset_id)
                    .write_i32(size.clamp(32, 256) as i32);
                let data = exec_op_value(&ffi, GuiOpCode::AssetThumbnailRender, &w.finish());
                let result = unbound_runtime::editor_gui_ffi::NativeThumbnailResult {
                    path: data
                        .get("path")
                        .and_then(|v| v.as_str())
                        .unwrap_or(&path)
                        .to_string(),
                    sub_asset_id: data
                        .get("subAssetId")
                        .and_then(|v| v.as_i64())
                        .unwrap_or(i64::from(sub_asset_id))
                        as i32,
                    kind: data
                        .get("kind")
                        .and_then(|v| v.as_str())
                        .unwrap_or("icon")
                        .to_string(),
                    texture_handle: data
                        .get("textureHandle")
                        .and_then(|v| v.as_i64())
                        .map(|h| h as u64)
                        .unwrap_or(0),
                    width: data.get("width").and_then(|v| v.as_u64()).unwrap_or(0) as u32,
                    height: data.get("height").and_then(|v| v.as_u64()).unwrap_or(0) as u32,
                    is_render_target: data
                        .get("isRenderTarget")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false),
                };
                NativeGuiResponse::AssetThumbnailRendered { result, epoch }
            }
            NativeGuiRequest::AnimationClipGet { path } => {
                let mut w = BinOpWriter::new();
                w.write_str(&path);
                let data = exec_op_value(&ffi, GuiOpCode::AnimationClipGet, &w.finish());
                NativeGuiResponse::AnimationClip { path, data }
            }
            NativeGuiRequest::AnimatorControllerInspect { path } => {
                let mut w = BinOpWriter::new();
                w.write_str(&path);
                let data = exec_op_value(&ffi, GuiOpCode::AnimatorControllerInspect, &w.finish());
                NativeGuiResponse::AnimatorController { path, data }
            }
            NativeGuiRequest::SceneValidate => {
                let report = exec_op_value(&ffi, GuiOpCode::SceneValidate, &[]);
                NativeGuiResponse::SceneValidate { report }
            }
            NativeGuiRequest::NavMeshState => {
                let data = exec_op_value(&ffi, GuiOpCode::NavMeshGet, &[]);
                NativeGuiResponse::NavMeshState {
                    data: parse_navmesh_state(&data),
                }
            }
            NativeGuiRequest::LightingState => {
                let data = exec_op_value(&ffi, GuiOpCode::LightingStateGet, &[]);
                NativeGuiResponse::LightingState {
                    data: parse_lighting_state(&data),
                }
            }
            NativeGuiRequest::LightExplorerState => {
                let data = exec_op_value(&ffi, GuiOpCode::LightExplorerGet, &[]);
                NativeGuiResponse::LightExplorerState {
                    data: parse_light_explorer_state(&data),
                }
            }
            NativeGuiRequest::AudioMixerState => {
                let data = exec_op_value(&ffi, GuiOpCode::AudioMixerStateGet, &[]);
                NativeGuiResponse::AudioMixerState {
                    data: parse_audio_mixer_state(&data),
                }
            }
            NativeGuiRequest::PhysicsDebugStats => {
                let data = exec_op_value(&ffi, GuiOpCode::PhysicsDebugStatsGet, &[]);
                NativeGuiResponse::PhysicsDebugStats {
                    data: parse_physics_debug_stats(&data),
                }
            }
            NativeGuiRequest::OcclusionState => {
                let data = exec_op_value(&ffi, GuiOpCode::OcclusionStateGet, &[]);
                NativeGuiResponse::OcclusionState {
                    data: parse_occlusion_state(&data),
                }
            }
        }
    }
}
