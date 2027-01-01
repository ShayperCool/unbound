use serde_json::Value;
use std::time::Duration;
use unbound_editor_ui::{
    NativeGuiRequest, NativeGuiResponse,
    imgui_stream::{GuiCmd, GuiStreamSnapshot},
    state::{
        AudioMixerStateData, BakedLightmapEntry, ComponentPropMeta, ComponentSummary,
        GameObjectNode, LightExplorerData, LightExplorerEmissiveRow, LightExplorerLightProbeRow,
        LightExplorerLightRow, LightExplorerProbeRow, LightingStateData, LiveAudioMixerAsset,
        LiveAudioMixerGroup, LiveAudioMixerSnapshot, LiveAudioSourceRow, NavMeshAreaEntry,
        NavMeshStateData, OcclusionStateData, OcclusionVolumeRow, PhysicsDebugStatsData,
        PrefabOverridesData, RuntimeStatsData, SceneTree,
    },
};
use unbound_runtime::editor_gui_ffi::{
    NativeAssetPreviewInfo, NativeAudioPlaybackState, NativeAudioWaveform,
};

pub(super) fn empty_native_gui_response(req: NativeGuiRequest) -> NativeGuiResponse {
    match req {
        NativeGuiRequest::Hierarchy => NativeGuiResponse::Hierarchy {
            scenes: Vec::new(),
            elapsed: Duration::ZERO,
        },
        NativeGuiRequest::AssetList { .. } => NativeGuiResponse::AssetList { assets: Vec::new() },
        NativeGuiRequest::InspectorTransform { go_id, .. } => {
            NativeGuiResponse::InspectorTransform {
                go_id,
                transform: None,
            }
        }
        NativeGuiRequest::InspectorProps { go_id, comp_id, .. } => {
            NativeGuiResponse::InspectorProps {
                go_id,
                comp_id,
                props: Vec::new(),
                meta: ComponentPropMeta::default(),
            }
        }
        NativeGuiRequest::ComponentCatalog => NativeGuiResponse::ComponentCatalog {
            generation: 0,
            items: Vec::new(),
        },
        NativeGuiRequest::FindReferencesInScene { label, .. } => {
            NativeGuiResponse::FindReferencesInScene {
                label,
                matches: Vec::new(),
            }
        }
        NativeGuiRequest::MaterialProperties { path } => NativeGuiResponse::MaterialProperties {
            path,
            props: Vec::new(),
        },
        NativeGuiRequest::InspectorCustomGui { go_id, comp_id, .. }
        | NativeGuiRequest::InspectorCustomGuiEvents { go_id, comp_id, .. } => {
            NativeGuiResponse::InspectorCustomGui {
                go_id,
                comp_id,
                stream: GuiStreamSnapshot::default(),
            }
        }
        NativeGuiRequest::CustomWindowsList => NativeGuiResponse::CustomWindowsList {
            windows: Vec::new(),
        },
        NativeGuiRequest::CustomWindowRender { window_id, .. }
        | NativeGuiRequest::CustomWindowEvents { window_id, .. } => {
            NativeGuiResponse::CustomWindowRender {
                window_id,
                stream: GuiStreamSnapshot::default(),
            }
        }
        NativeGuiRequest::RuntimeStats => NativeGuiResponse::RuntimeStats {
            stats: RuntimeStatsData::default(),
        },
        NativeGuiRequest::TagsLayers => NativeGuiResponse::TagsLayers { data: Value::Null },
        NativeGuiRequest::RenderSettings => NativeGuiResponse::RenderSettings { data: Value::Null },
        NativeGuiRequest::PhysicsSettings => {
            NativeGuiResponse::PhysicsSettings { data: Value::Null }
        }
        NativeGuiRequest::BuildSettings => NativeGuiResponse::BuildSettings { data: Value::Null },
        NativeGuiRequest::QualitySettings => {
            NativeGuiResponse::QualitySettings { data: Value::Null }
        }
        NativeGuiRequest::PlayerSettings => NativeGuiResponse::PlayerSettings { data: Value::Null },
        NativeGuiRequest::ProjectSettings { key, .. } => NativeGuiResponse::ProjectSettingsPage {
            key,
            result: Err("Editor bridge unavailable".into()),
        },
        NativeGuiRequest::PackagesList => NativeGuiResponse::PackagesList { data: Value::Null },
        NativeGuiRequest::MenuList { .. } => NativeGuiResponse::DynamicMenus { items: Vec::new() },
        NativeGuiRequest::PrefabOverrides { go_id } => NativeGuiResponse::PrefabOverrides {
            go_id,
            overrides: PrefabOverridesData::default(),
        },
        NativeGuiRequest::AssetInfo { path } => NativeGuiResponse::AssetInfo {
            path,
            info: Value::Null,
        },
        NativeGuiRequest::AssetProperties { path } => NativeGuiResponse::AssetProperties {
            path,
            props: Vec::new(),
        },
        NativeGuiRequest::ImporterGet { path } => NativeGuiResponse::ImporterData {
            path,
            result: Err("Editor bridge unavailable".into()),
        },
        NativeGuiRequest::AssetCustomGui { path, .. }
        | NativeGuiRequest::AssetCustomGuiEvents { path, .. } => {
            NativeGuiResponse::AssetCustomGui {
                path,
                stream: GuiStreamSnapshot::default(),
            }
        }
        NativeGuiRequest::ShaderListGet => NativeGuiResponse::ShaderList {
            shaders: Vec::new(),
        },
        NativeGuiRequest::AssetPreviewUpdate { path, .. } => {
            NativeGuiResponse::AssetPreviewUpdated {
                path,
                info: NativeAssetPreviewInfo::default(),
            }
        }
        NativeGuiRequest::AudioPreviewWaveform { path, .. } => NativeGuiResponse::AudioWaveform {
            waveform: NativeAudioWaveform {
                path,
                ..Default::default()
            },
        },
        NativeGuiRequest::AudioPreviewPlayStop { .. } => NativeGuiResponse::AudioPlayback {
            playback: NativeAudioPlaybackState::default(),
        },
        NativeGuiRequest::AssetFind { query_id, .. } => NativeGuiResponse::AssetFind {
            query_id,
            results: Vec::new(),
        },
        NativeGuiRequest::AssetSubAssetsGet { path } => NativeGuiResponse::AssetSubAssets {
            path,
            sub_assets: Vec::new(),
        },
        NativeGuiRequest::AssetThumbnailRender {
            path,
            sub_asset_id,
            epoch,
            ..
        } => NativeGuiResponse::AssetThumbnailRendered {
            result: unbound_runtime::editor_gui_ffi::NativeThumbnailResult {
                path,
                sub_asset_id,
                kind: "icon".into(),
                ..Default::default()
            },
            epoch,
        },
        NativeGuiRequest::AnimationClipGet { path } => NativeGuiResponse::AnimationClip {
            path,
            data: Value::Null,
        },
        NativeGuiRequest::AnimatorControllerInspect { path } => {
            NativeGuiResponse::AnimatorController {
                path,
                data: Value::Null,
            }
        }
        NativeGuiRequest::SceneValidate => NativeGuiResponse::SceneValidate {
            report: Value::Null,
        },
        NativeGuiRequest::NavMeshState => NativeGuiResponse::NavMeshState {
            data: NavMeshStateData::default(),
        },
        NativeGuiRequest::LightingState => NativeGuiResponse::LightingState {
            data: LightingStateData::default(),
        },
        NativeGuiRequest::LightExplorerState => NativeGuiResponse::LightExplorerState {
            data: LightExplorerData::default(),
        },
        NativeGuiRequest::AudioMixerState => NativeGuiResponse::AudioMixerState {
            data: AudioMixerStateData::default(),
        },
        NativeGuiRequest::PhysicsDebugStats => NativeGuiResponse::PhysicsDebugStats {
            data: PhysicsDebugStatsData::default(),
        },
        NativeGuiRequest::OcclusionState => NativeGuiResponse::OcclusionState {
            data: OcclusionStateData::default(),
        },
    }
}

fn parse_bin_color_arr(v: Option<&Value>, fallback: [f32; 4]) -> [f32; 4] {
    let Some(v) = v else {
        return fallback;
    };
    if let Some(arr) = v.as_array()
        && arr.len() >= 3
    {
        return [
            arr[0].as_f64().unwrap_or(fallback[0] as f64) as f32,
            arr[1].as_f64().unwrap_or(fallback[1] as f64) as f32,
            arr[2].as_f64().unwrap_or(fallback[2] as f64) as f32,
            arr.get(3)
                .and_then(|x| x.as_f64())
                .unwrap_or(fallback[3] as f64) as f32,
        ];
    }
    if let Some(obj) = v.as_object() {
        return [
            obj.get("r")
                .and_then(|x| x.as_f64())
                .unwrap_or(fallback[0] as f64) as f32,
            obj.get("g")
                .and_then(|x| x.as_f64())
                .unwrap_or(fallback[1] as f64) as f32,
            obj.get("b")
                .and_then(|x| x.as_f64())
                .unwrap_or(fallback[2] as f64) as f32,
            obj.get("a")
                .and_then(|x| x.as_f64())
                .unwrap_or(fallback[3] as f64) as f32,
        ];
    }
    fallback
}

pub(super) fn parse_navmesh_state(v: &Value) -> NavMeshStateData {
    let mut out = NavMeshStateData::default();
    if v.is_null() {
        return out;
    }
    out.loaded = true;
    out.has_data = v.get("hasData").and_then(|x| x.as_bool()).unwrap_or(false);
    out.tile_count = v.get("tileCount").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
    out.polygon_count = v.get("polygonCount").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
    out.vertex_count = v.get("vertexCount").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
    out.triangle_count = v.get("triangleCount").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
    out.source_count = v.get("sourceCount").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
    out.agent_radius = v.get("agentRadius").and_then(|x| x.as_f64()).unwrap_or(0.5) as f32;
    out.agent_height = v.get("agentHeight").and_then(|x| x.as_f64()).unwrap_or(2.0) as f32;
    out.agent_slope = v.get("agentSlope").and_then(|x| x.as_f64()).unwrap_or(45.0) as f32;
    out.agent_climb = v.get("agentClimb").and_then(|x| x.as_f64()).unwrap_or(0.4) as f32;
    out.show_overlay = v
        .get("showNavMesh")
        .and_then(|x| x.as_bool())
        .unwrap_or(false);
    if let Some(arr) = v.get("areas").and_then(|x| x.as_array()) {
        out.areas = arr
            .iter()
            .map(|a| NavMeshAreaEntry {
                index: a.get("index").and_then(|x| x.as_i64()).unwrap_or(0) as i32,
                name: a
                    .get("name")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .to_string(),
                cost: a.get("cost").and_then(|x| x.as_f64()).unwrap_or(1.0) as f32,
                builtin: a.get("builtin").and_then(|x| x.as_bool()).unwrap_or(false),
            })
            .collect();
    }
    out
}

pub(super) fn parse_lighting_state(v: &Value) -> LightingStateData {
    let mut out = LightingStateData::default();
    if v.is_null() {
        return out;
    }
    out.loaded = true;
    out.has_settings_asset = v
        .get("hasSettingsAsset")
        .and_then(|x| x.as_bool())
        .unwrap_or(false);
    out.baked_gi = v.get("bakedGI").and_then(|x| x.as_bool()).unwrap_or(true);
    out.realtime_gi = v
        .get("realtimeGI")
        .and_then(|x| x.as_bool())
        .unwrap_or(false);
    out.lightmaps_mode = v
        .get("lightmapsMode")
        .and_then(|x| x.as_str())
        .unwrap_or("CombinedDirectional")
        .to_string();
    out.lightmap_max_size = v
        .get("lightmapMaxSize")
        .and_then(|x| x.as_i64())
        .unwrap_or(1024) as i32;
    out.lightmap_resolution = v
        .get("lightmapResolution")
        .and_then(|x| x.as_f64())
        .unwrap_or(40.0) as f32;
    out.max_bounces = v.get("maxBounces").and_then(|x| x.as_i64()).unwrap_or(2) as i32;
    out.ambient_occlusion = v
        .get("ambientOcclusion")
        .and_then(|x| x.as_bool())
        .unwrap_or(false);
    out.is_baking = v.get("isBaking").and_then(|x| x.as_bool()).unwrap_or(false);
    out.lightmap_count = v.get("lightmapCount").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
    out.light_probe_count = v
        .get("lightProbeCount")
        .and_then(|x| x.as_u64())
        .unwrap_or(0) as u32;
    out.last_bake_ms = v.get("lastBakeMs").and_then(|x| x.as_f64()).unwrap_or(0.0);
    if let Some(arr) = v.get("lightmaps").and_then(|x| x.as_array()) {
        out.lightmaps = arr
            .iter()
            .map(|m| BakedLightmapEntry {
                index: m.get("index").and_then(|x| x.as_u64()).unwrap_or(0) as u32,
                width: m.get("width").and_then(|x| x.as_u64()).unwrap_or(0) as u32,
                height: m.get("height").and_then(|x| x.as_u64()).unwrap_or(0) as u32,
                has_color: m.get("hasColor").and_then(|x| x.as_bool()).unwrap_or(false),
                has_dir: m.get("hasDir").and_then(|x| x.as_bool()).unwrap_or(false),
                has_shadow_mask: m
                    .get("hasShadowMask")
                    .and_then(|x| x.as_bool())
                    .unwrap_or(false),
            })
            .collect();
    }
    out
}

pub(super) fn parse_light_explorer_state(v: &Value) -> LightExplorerData {
    let mut out = LightExplorerData::default();
    if v.is_null() {
        return out;
    }
    out.loaded = true;
    if let Some(arr) = v.get("lights").and_then(|x| x.as_array()) {
        out.lights = arr
            .iter()
            .map(|l| LightExplorerLightRow {
                go_id: l.get("goId").and_then(|x| x.as_str()).unwrap_or("").into(),
                comp_id: l
                    .get("compId")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .into(),
                go_name: l
                    .get("goName")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .into(),
                go_path: l
                    .get("goPath")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .into(),
                active: l.get("active").and_then(|x| x.as_bool()).unwrap_or(true),
                enabled: l.get("enabled").and_then(|x| x.as_bool()).unwrap_or(true),
                layer: l.get("layer").and_then(|x| x.as_i64()).unwrap_or(0) as i32,
                is_static: l.get("isStatic").and_then(|x| x.as_bool()).unwrap_or(false),
                light_type: l
                    .get("lightType")
                    .and_then(|x| x.as_str())
                    .unwrap_or("Point")
                    .into(),
                light_mode: l
                    .get("lightMode")
                    .and_then(|x| x.as_str())
                    .unwrap_or("Realtime")
                    .into(),
                color: parse_bin_color_arr(l.get("color"), [1.0, 1.0, 1.0, 1.0]),
                intensity: l.get("intensity").and_then(|x| x.as_f64()).unwrap_or(1.0) as f32,
                range: l.get("range").and_then(|x| x.as_f64()).unwrap_or(10.0) as f32,
                shadows: l
                    .get("shadows")
                    .and_then(|x| x.as_str())
                    .unwrap_or("None")
                    .into(),
            })
            .collect();
    }
    if let Some(arr) = v.get("reflectionProbes").and_then(|x| x.as_array()) {
        out.reflection_probes = arr
            .iter()
            .map(|p| LightExplorerProbeRow {
                go_id: p.get("goId").and_then(|x| x.as_str()).unwrap_or("").into(),
                comp_id: p
                    .get("compId")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .into(),
                go_name: p
                    .get("goName")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .into(),
                go_path: p
                    .get("goPath")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .into(),
                active: p.get("active").and_then(|x| x.as_bool()).unwrap_or(true),
                enabled: p.get("enabled").and_then(|x| x.as_bool()).unwrap_or(true),
                mode: p
                    .get("mode")
                    .and_then(|x| x.as_str())
                    .unwrap_or("Baked")
                    .into(),
                resolution: p.get("resolution").and_then(|x| x.as_i64()).unwrap_or(128) as i32,
                intensity: p.get("intensity").and_then(|x| x.as_f64()).unwrap_or(1.0) as f32,
                box_projection: p
                    .get("boxProjection")
                    .and_then(|x| x.as_bool())
                    .unwrap_or(false),
            })
            .collect();
    }
    if let Some(arr) = v.get("lightProbes").and_then(|x| x.as_array()) {
        out.light_probes = arr
            .iter()
            .map(|p| LightExplorerLightProbeRow {
                go_id: p.get("goId").and_then(|x| x.as_str()).unwrap_or("").into(),
                comp_id: p
                    .get("compId")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .into(),
                go_name: p
                    .get("goName")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .into(),
                go_path: p
                    .get("goPath")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .into(),
                active: p.get("active").and_then(|x| x.as_bool()).unwrap_or(true),
                enabled: p.get("enabled").and_then(|x| x.as_bool()).unwrap_or(true),
                probe_count: p.get("probeCount").and_then(|x| x.as_u64()).unwrap_or(0) as u32,
            })
            .collect();
    }
    if let Some(arr) = v.get("emissives").and_then(|x| x.as_array()) {
        out.emissives = arr
            .iter()
            .map(|e| LightExplorerEmissiveRow {
                go_id: e.get("goId").and_then(|x| x.as_str()).unwrap_or("").into(),
                comp_id: e
                    .get("compId")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .into(),
                go_name: e
                    .get("goName")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .into(),
                go_path: e
                    .get("goPath")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .into(),
                material_name: e
                    .get("materialName")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .into(),
                emission_color: parse_bin_color_arr(e.get("emissionColor"), [1.0, 1.0, 1.0, 1.0]),
            })
            .collect();
    }
    out
}

pub(super) fn parse_audio_mixer_state(v: &Value) -> AudioMixerStateData {
    let mut out = AudioMixerStateData::default();
    let (master_l, master_r, group_peaks) = unbound_runtime::state::read_audio_meter_peaks();
    out.master_peak_left = master_l;
    out.master_peak_right = master_r;
    if v.is_null() {
        return out;
    }
    out.loaded = true;
    out.master_volume_db = v
        .get("masterVolumeDb")
        .and_then(|x| x.as_f64())
        .unwrap_or(0.0) as f32;
    out.master_paused = v
        .get("masterPaused")
        .and_then(|x| x.as_bool())
        .unwrap_or(false);
    if let Some(arr) = v.get("mixers").and_then(|x| x.as_array()) {
        out.mixers = arr
            .iter()
            .map(|m| {
                let groups = m
                    .get("groups")
                    .and_then(|x| x.as_array())
                    .map(|ga| {
                        ga.iter()
                            .map(|g| {
                                let handle = g
                                    .get("handle")
                                    .and_then(|x| x.as_i64())
                                    .map(|h| h as u64)
                                    .unwrap_or(0);
                                let (pl, pr) = group_peaks
                                    .iter()
                                    .find(|(h, _, _)| *h == handle && handle != 0)
                                    .map(|&(_, l, r)| (l, r))
                                    .unwrap_or((0.0, 0.0));
                                LiveAudioMixerGroup {
                                    name: g
                                        .get("name")
                                        .and_then(|x| x.as_str())
                                        .unwrap_or("Group")
                                        .into(),
                                    path: g
                                        .get("path")
                                        .and_then(|x| x.as_str())
                                        .unwrap_or("")
                                        .into(),
                                    group_id: g
                                        .get("groupId")
                                        .and_then(|x| x.as_str())
                                        .unwrap_or("")
                                        .into(),
                                    handle,
                                    volume_db: g
                                        .get("volumeDb")
                                        .and_then(|x| x.as_f64())
                                        .unwrap_or(0.0)
                                        as f32,
                                    pitch: g.get("pitch").and_then(|x| x.as_f64()).unwrap_or(1.0)
                                        as f32,
                                    muted: g
                                        .get("muted")
                                        .and_then(|x| x.as_bool())
                                        .unwrap_or(false),
                                    solo: g.get("solo").and_then(|x| x.as_bool()).unwrap_or(false),
                                    bypass_effects: g
                                        .get("bypassEffects")
                                        .and_then(|x| x.as_bool())
                                        .unwrap_or(false),
                                    peak_left: pl,
                                    peak_right: pr,
                                }
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let snapshots = m
                    .get("snapshots")
                    .and_then(|x| x.as_array())
                    .map(|sa| {
                        sa.iter()
                            .map(|s| LiveAudioMixerSnapshot {
                                name: s.get("name").and_then(|x| x.as_str()).unwrap_or("").into(),
                                active: s.get("active").and_then(|x| x.as_bool()).unwrap_or(false),
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                LiveAudioMixerAsset {
                    name: m
                        .get("name")
                        .and_then(|x| x.as_str())
                        .unwrap_or("AudioMixer")
                        .into(),
                    path: m.get("path").and_then(|x| x.as_str()).unwrap_or("").into(),
                    groups,
                    snapshots,
                }
            })
            .collect();
    }
    if let Some(arr) = v.get("sources").and_then(|x| x.as_array()) {
        out.sources = arr
            .iter()
            .map(|s| LiveAudioSourceRow {
                go_id: s.get("goId").and_then(|x| x.as_str()).unwrap_or("").into(),
                comp_id: s
                    .get("compId")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .into(),
                go_name: s
                    .get("goName")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .into(),
                go_path: s
                    .get("goPath")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .into(),
                clip_name: s
                    .get("clipName")
                    .and_then(|x| x.as_str())
                    .unwrap_or("None")
                    .into(),
                enabled: s.get("enabled").and_then(|x| x.as_bool()).unwrap_or(true),
                volume: s.get("volume").and_then(|x| x.as_f64()).unwrap_or(1.0) as f32,
                pitch: s.get("pitch").and_then(|x| x.as_f64()).unwrap_or(1.0) as f32,
                mute: s.get("mute").and_then(|x| x.as_bool()).unwrap_or(false),
                looping: s.get("loop").and_then(|x| x.as_bool()).unwrap_or(false),
                is_playing: s
                    .get("isPlaying")
                    .and_then(|x| x.as_bool())
                    .unwrap_or(false),
                mixer_group: s
                    .get("mixerGroup")
                    .and_then(|x| x.as_str())
                    .unwrap_or("Master")
                    .into(),
            })
            .collect();
    }
    out
}

pub(super) fn parse_physics_debug_stats(v: &Value) -> PhysicsDebugStatsData {
    let mut out = PhysicsDebugStatsData::default();
    if v.is_null() {
        return out;
    }
    out.loaded = true;
    out.rigidbodies_3d = v.get("rigidbodies3d").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
    out.awake_3d = v.get("awake3d").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
    out.sleeping_3d = v.get("sleeping3d").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
    out.kinematic_3d = v.get("kinematic3d").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
    out.static_colliders_3d = v
        .get("staticColliders3d")
        .and_then(|x| x.as_u64())
        .unwrap_or(0) as u32;
    out.dynamic_colliders_3d = v
        .get("dynamicColliders3d")
        .and_then(|x| x.as_u64())
        .unwrap_or(0) as u32;
    out.triggers_3d = v.get("triggers3d").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
    out.contacts_3d = v.get("contacts3d").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
    out.rigidbodies_2d = v.get("rigidbodies2d").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
    out.awake_2d = v.get("awake2d").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
    out.sleeping_2d = v.get("sleeping2d").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
    out.kinematic_2d = v.get("kinematic2d").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
    out.static_colliders_2d = v
        .get("staticColliders2d")
        .and_then(|x| x.as_u64())
        .unwrap_or(0) as u32;
    out.dynamic_colliders_2d = v
        .get("dynamicColliders2d")
        .and_then(|x| x.as_u64())
        .unwrap_or(0) as u32;
    out.triggers_2d = v.get("triggers2d").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
    out.overlay_flags = v
        .get("physicsDebugFlags")
        .and_then(|x| x.as_u64())
        .unwrap_or(0) as u32;
    out
}

pub(super) fn parse_occlusion_state(v: &Value) -> OcclusionStateData {
    let mut out = OcclusionStateData::default();
    if v.is_null() {
        return out;
    }
    out.loaded = true;
    out.smallest_occluder = v
        .get("smallestOccluder")
        .and_then(|x| x.as_f64())
        .unwrap_or(5.0) as f32;
    out.smallest_hole = v
        .get("smallestHole")
        .and_then(|x| x.as_f64())
        .unwrap_or(0.25) as f32;
    out.backface_threshold = v
        .get("backfaceThreshold")
        .and_then(|x| x.as_f64())
        .unwrap_or(100.0) as f32;
    out.occluder_static_count = v
        .get("occluderStaticCount")
        .and_then(|x| x.as_u64())
        .unwrap_or(0) as u32;
    out.occludee_static_count = v
        .get("occludeeStaticCount")
        .and_then(|x| x.as_u64())
        .unwrap_or(0) as u32;
    out.occlusion_area_count = v
        .get("occlusionAreaCount")
        .and_then(|x| x.as_u64())
        .unwrap_or(0) as u32;
    out.occlusion_portal_count = v
        .get("occlusionPortalCount")
        .and_then(|x| x.as_u64())
        .unwrap_or(0) as u32;
    out.baked_cell_count = v
        .get("bakedCellCount")
        .and_then(|x| x.as_u64())
        .unwrap_or(0) as u32;
    out.has_baked_data = v
        .get("hasBakedData")
        .and_then(|x| x.as_bool())
        .unwrap_or(false);
    out.data_size_kb = v.get("dataSizeKb").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
    out.show_visualization = v
        .get("showVisualization")
        .and_then(|x| x.as_bool())
        .unwrap_or(false);
    if let Some(arr) = v.get("volumes").and_then(|x| x.as_array()) {
        out.volumes = arr
            .iter()
            .map(|row| {
                let sz = row.get("size");
                let size = if let Some(a) = sz.and_then(|s| s.as_array())
                    && a.len() >= 3
                {
                    [
                        a[0].as_f64().unwrap_or(1.0) as f32,
                        a[1].as_f64().unwrap_or(1.0) as f32,
                        a[2].as_f64().unwrap_or(1.0) as f32,
                    ]
                } else {
                    [1.0, 1.0, 1.0]
                };
                OcclusionVolumeRow {
                    go_id: row
                        .get("goId")
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .into(),
                    name: row
                        .get("name")
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .into(),
                    kind: row
                        .get("kind")
                        .and_then(|x| x.as_str())
                        .unwrap_or("OcclusionArea")
                        .into(),
                    open: row.get("open").and_then(|x| x.as_bool()).unwrap_or(true),
                    size,
                }
            })
            .collect();
    }
    out
}

pub(super) fn convert_native_scene(
    s: unbound_runtime::editor_gui_ffi::NativeSceneTree,
) -> SceneTree {
    SceneTree {
        handle: s.handle,
        name: s.name,
        path: s.path,
        is_loaded: s.is_loaded,
        is_dirty: s.is_dirty,
        is_active: s.is_active,
        is_stage_isolated: s.is_stage_isolated,
        visibility_enabled: s.visibility_enabled,
        picking_enabled: s.picking_enabled,
        roots: s.roots.into_iter().map(convert_native_go).collect(),
    }
}

fn convert_native_go(n: unbound_runtime::editor_gui_ffi::NativeGameObjectNode) -> GameObjectNode {
    GameObjectNode {
        id: n.id,
        instance_id: n.instance_id,
        name: n.name,
        path: n.path,
        active_self: n.active_self,
        active_in_hierarchy: n.active_in_hierarchy,
        tag: n.tag,
        layer: n.layer,
        is_static: n.is_static,
        is_prefab_instance: n.is_prefab_instance,
        is_prefab_root: n.is_prefab_root,
        is_prefab_variant: n.is_prefab_variant,
        is_added_gameobject_override: n.is_added_gameobject_override,
        is_prefab_asset_missing: n.is_prefab_asset_missing,
        prefab_asset_path: n.prefab_asset_path,
        has_prefab_overrides: n.has_prefab_overrides,
        is_hidden_in_scene: n.is_hidden_in_scene,
        is_hidden_by_parent: n.is_hidden_by_parent,
        has_hidden_descendants: n.has_hidden_descendants,
        is_picking_disabled: n.is_picking_disabled,
        is_picking_disabled_by_parent: n.is_picking_disabled_by_parent,
        has_picking_disabled_descendants: n.has_picking_disabled_descendants,
        components: n
            .components
            .into_iter()
            .map(|c| ComponentSummary {
                id: c.id,
                type_name: c.type_name,
                short_name: c.short_name,
                enabled: c.enabled,
            })
            .collect(),
        children: n.children.into_iter().map(convert_native_go).collect(),
    }
}

pub(super) fn convert_gui_events_to_native(
    events: Vec<unbound_editor_ui::imgui_stream::GuiEvent>,
) -> Vec<unbound_runtime::editor_gui_ffi::NativeGuiEvent> {
    events
        .into_iter()
        .map(|e| unbound_runtime::editor_gui_ffi::NativeGuiEvent {
            control_id: e.control_id,
            kind: e.kind,
            value: e.value,
        })
        .collect()
}

pub(super) fn convert_native_gui_stream(
    s: unbound_runtime::editor_gui_ffi::NativeGuiStreamSnapshot,
) -> GuiStreamSnapshot {
    GuiStreamSnapshot {
        has_custom_editor: s.has_custom_editor,
        editor_type: s.editor_type,
        title: s.title,
        commands: s
            .commands
            .into_iter()
            .map(|c| GuiCmd {
                id: c.id,
                kind: c.kind,
                label: c.label,
                text: c.text,
                tooltip: c.tooltip,
                value: c.value,
                min: c.min,
                max: c.max,
                options: c.options,
                message_type: c.message_type,
                enabled: c.enabled,
                bold: c.bold,
                indent: c.indent,
                object_type: c.object_type,
                rect: c.rect,
                texture: c
                    .texture
                    .map(|t| unbound_editor_ui::imgui_stream::GuiTextureRef {
                        handle: t.handle,
                        width: t.width,
                        height: t.height,
                        uv: t.uv,
                        tint: t.tint,
                        channel_mask: t.channel_mask,
                        mip_level: t.mip_level,
                    }),
                color: c.color,
                stroke_color: c.stroke_color,
                thickness: c.thickness,
                points: c.points,
                corner_radii: c.corner_radii,
                font_size: c.font_size,
                text_align: c.text_align,
                italic: c.italic,
                wrap: c.wrap,
                border_widths: c.border_widths,
                border_colors: c.border_colors,
                mesh: c.mesh.map(|m| unbound_editor_ui::imgui_stream::GuiMesh {
                    positions: m.positions,
                    colors: m.colors,
                    indices: m.indices,
                }),
            })
            .collect(),
        error: s.error,
    }
}
