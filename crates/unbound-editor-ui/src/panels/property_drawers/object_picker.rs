//! Inspector drag-and-drop payloads, ping events, type compatibility checks,
//! and the searchable floating Object Picker modal.

use crate::{
    bridge::{EditorBridge, NativeGuiCommand, NativeGuiRequest, RefreshFlags},
    state::{AssetEntry, EditorState, ObjectPickerState, ObjectPickerTab, PickerTarget},
    widgets::{self, IconKind},
};
use egui::{Color32, Margin, RichText, Sense, vec2};
use serde_json::{Value, json};

/// Transient drag-and-drop payload exposed to `ObjectField` drawers for the current frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InspectorDragPayload {
    HierarchyObject {
        id: String,
        name: String,
        component_short_names: Vec<String>,
        component_full_names: Vec<String>,
    },
    ProjectAsset {
        path: String,
        asset_type: String,
        short_type: String,
    },
    ProjectSubAsset {
        object_id: String,
        path: String,
        name: String,
        asset_type: String,
        short_type: String,
    },
}

/// Ping request emitted when the user clicks an assigned `ObjectField` body.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ObjectPingRequest {
    AssetPath { path: String, name: String },
    SceneInstance { instance_id: i64, name: String },
}

pub(crate) fn set_frame_drag_payload(ctx: &egui::Context, payload: Option<InspectorDragPayload>) {
    let key = egui::Id::NULL.with("unbound_inspector_drag_payload");
    let ping_key = egui::Id::NULL.with("unbound_inspector_ping_req");
    let consumed_key = egui::Id::NULL.with("unbound_inspector_drop_consumed");
    ctx.data_mut(|d| {
        match payload {
            Some(p) => {
                d.insert_temp(key, p);
            }
            None => d.remove::<InspectorDragPayload>(key),
        }
        d.remove::<ObjectPingRequest>(ping_key);
        d.insert_temp(consumed_key, false);
    });
}

pub(crate) fn take_frame_object_field_events(
    ctx: &egui::Context,
) -> (Option<ObjectPingRequest>, bool) {
    let ping_key = egui::Id::NULL.with("unbound_inspector_ping_req");
    let consumed_key = egui::Id::NULL.with("unbound_inspector_drop_consumed");
    ctx.data_mut(|d| {
        let ping = d.get_temp::<ObjectPingRequest>(ping_key);
        d.remove::<ObjectPingRequest>(ping_key);
        let consumed = d.get_temp::<bool>(consumed_key).unwrap_or(false);
        d.insert_temp(consumed_key, false);
        (ping, consumed)
    })
}

/// Returns whether a Hierarchy or Project drag payload can be dropped onto an `ObjectField`
/// expecting `expected_type` (e.g. `"Material"`, `"Texture2D"`, `"Transform"`, `"GameObject"`).
pub fn is_drag_compatible_with_object_field(
    payload: &InspectorDragPayload,
    expected_type: &str,
) -> bool {
    let exp = expected_type.trim().to_ascii_lowercase();
    if exp.is_empty() || exp == "object" {
        return true;
    }
    match payload {
        InspectorDragPayload::HierarchyObject {
            component_short_names,
            component_full_names,
            ..
        } => {
            if exp == "gameobject" || exp == "transform" || exp == "component" {
                return true;
            }
            component_short_names.iter().any(|s| {
                let sl = s.to_ascii_lowercase();
                sl == exp || sl.contains(&exp)
            }) || component_full_names.iter().any(|s| {
                let sl = s.to_ascii_lowercase();
                sl == exp || sl.ends_with(&format!(".{exp}"))
            }) || (exp == "monobehaviour"
                && component_short_names
                    .iter()
                    .any(|s| s != "Transform" && s != "RectTransform"))
                || (exp == "collider"
                    && component_short_names
                        .iter()
                        .any(|s| s.to_ascii_lowercase().contains("collider")))
                || (exp == "renderer"
                    && component_short_names
                        .iter()
                        .any(|s| s.to_ascii_lowercase().contains("renderer")))
        }
        InspectorDragPayload::ProjectSubAsset {
            asset_type,
            short_type,
            ..
        } => {
            let st = short_type.to_ascii_lowercase();
            let at = asset_type.to_ascii_lowercase();
            if st == exp || at == exp || at.ends_with(&format!(".{exp}")) {
                return true;
            }
            match exp.as_str() {
                "texture" | "texture2d" => st.contains("texture"),
                "sprite" => st == "sprite",
                "mesh" => st == "mesh",
                "material" => st.contains("material"),
                "animationclip" | "motion" => st.contains("animationclip"),
                "avatar" => st == "avatar",
                _ => false,
            }
        }
        InspectorDragPayload::ProjectAsset {
            path,
            asset_type,
            short_type,
        } => {
            let st = short_type.to_ascii_lowercase();
            let at = asset_type.to_ascii_lowercase();
            let lp = path.to_ascii_lowercase();
            if st == exp || at == exp || at.ends_with(&format!(".{exp}")) {
                return true;
            }
            match exp.as_str() {
                "material" => lp.ends_with(".mat") || st.contains("material"),
                "texture" | "texture2d" => {
                    lp.ends_with(".png")
                        || lp.ends_with(".jpg")
                        || lp.ends_with(".jpeg")
                        || lp.ends_with(".tga")
                        || lp.ends_with(".psd")
                        || lp.ends_with(".exr")
                        || st.contains("texture")
                }
                "sprite" => {
                    lp.ends_with(".png")
                        || lp.ends_with(".jpg")
                        || lp.ends_with(".tga")
                        || st.contains("sprite")
                        || st.contains("texture")
                }
                "mesh" => {
                    lp.ends_with(".fbx")
                        || lp.ends_with(".obj")
                        || lp.ends_with(".glb")
                        || lp.ends_with(".gltf")
                        || lp.ends_with(".mesh")
                        || st.contains("mesh")
                }
                "audioclip" => {
                    lp.ends_with(".wav")
                        || lp.ends_with(".ogg")
                        || lp.ends_with(".mp3")
                        || st.contains("audio")
                }
                "shader" => lp.ends_with(".shader") || st.contains("shader"),
                "animationclip" => lp.ends_with(".anim") || st.contains("animationclip"),
                "runtimeanimatorcontroller" | "animatorcontroller" => {
                    lp.ends_with(".controller") || st.contains("animator")
                }
                "gameobject" => lp.ends_with(".prefab") || lp.ends_with(".fbx"),
                "font" => lp.ends_with(".ttf") || lp.ends_with(".otf") || st.contains("font"),
                "monoscript" => lp.ends_with(".cs") || st.contains("monoscript"),
                "physicmaterial" | "physicsmaterial" => {
                    lp.ends_with(".physicmaterial") || lp.ends_with(".physicsmaterial")
                }
                _ => st.contains(&exp) || at.contains(&exp),
            }
        }
    }
}

pub fn handle_picker_event(
    events: &mut Vec<crate::imgui_stream::GuiEvent>,
    picker: &mut Option<ObjectPickerState>,
    bridge: &EditorBridge,
    target: impl FnOnce() -> PickerTarget,
) {
    if let Some(pos) = events.iter().position(|event| event.kind == "pick") {
        let event = events.remove(pos);
        open_picker_for(
            picker,
            bridge,
            target(),
            event.control_id,
            event.value.as_str().unwrap_or("Object").to_owned(),
        );
    }
}

pub(super) fn open_picker_for(
    slot: &mut Option<ObjectPickerState>,
    bridge: &EditorBridge,
    target: PickerTarget,
    property_path: String,
    expected_type: String,
) {
    let mut picker = ObjectPickerState {
        target,
        property_path,
        expected_type,
        search: String::new(),
        active_tab: ObjectPickerTab::Assets,
        query_id: 0,
        results: Vec::new(),
    };
    search_picker(&mut picker, bridge);
    *slot = Some(picker);
}

fn search_picker(picker: &mut ObjectPickerState, bridge: &EditorBridge) {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT_QUERY: AtomicU64 = AtomicU64::new(1);
    picker.query_id = NEXT_QUERY.fetch_add(1, Ordering::Relaxed);
    picker.results.clear();
    let asset_type = (!picker.expected_type.is_empty() && picker.expected_type != "Object")
        .then(|| picker.expected_type.clone());
    bridge.request_native(NativeGuiRequest::AssetFind {
        query_id: picker.query_id,
        query: (!picker.search.is_empty()).then(|| picker.search.clone()),
        asset_type,
        limit: 200,
    });
}

/// Renders the floating searchable Object Picker modal when `state.object_picker` is active.
pub fn show_object_picker_modal(
    ctx: &egui::Context,
    state: &mut EditorState,
    bridge: &EditorBridge,
) {
    let Some(mut picker) = state.object_picker.take() else {
        return;
    };
    let theme = state.theme.clone();
    let mut open = true;
    let mut picked_value: Option<Value> = None;
    let mut trigger_search = false;

    let title = if picker.expected_type.is_empty() {
        "Select Object".to_string()
    } else {
        format!("Select {}", picker.expected_type)
    };

    egui::Window::new(title)
        .id(egui::Id::NULL.with("unbound_object_picker_modal"))
        .open(&mut open)
        .collapsible(false)
        .resizable(true)
        .default_size(vec2(380.0, 420.0))
        .anchor(egui::Align2::CENTER_CENTER, vec2(0.0, 0.0))
        .show(ctx, |ui| {
            if widgets::search_field(
                ui,
                &theme,
                &mut picker.search,
                "Search assets or scene objects...",
            ) {
                trigger_search = true;
            }
            ui.add_space(6.0);

            let query_lower = picker.search.trim().to_ascii_lowercase();
            let type_lower = picker.expected_type.to_ascii_lowercase();
            let is_scene_candidate_type = matches!(
                picker.target,
                PickerTarget::Component(_) | PickerTarget::MultiComponent(_)
            ) && matches!(
                type_lower.as_str(),
                "" | "object"
                    | "gameobject"
                    | "transform"
                    | "component"
                    | "monobehaviour"
                    | "behaviour"
                    | "camera"
                    | "light"
                    | "rigidbody"
                    | "collider"
                    | "audiosource"
                    | "animator"
                    | "recttransform"
            );

            if is_scene_candidate_type {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    if ui
                        .selectable_label(
                            picker.active_tab == ObjectPickerTab::Assets,
                            RichText::new("Assets").size(11.5),
                        )
                        .clicked()
                    {
                        picker.active_tab = ObjectPickerTab::Assets;
                    }
                    if ui
                        .selectable_label(
                            picker.active_tab == ObjectPickerTab::Scene,
                            RichText::new("Scene").size(11.5),
                        )
                        .clicked()
                    {
                        picker.active_tab = ObjectPickerTab::Scene;
                    }
                });
                ui.add_space(4.0);
            } else {
                picker.active_tab = ObjectPickerTab::Assets;
            }

            // Merge RPC `asset_find` results with local cached `state.assets` fallback.
            let asset_items: Vec<&AssetEntry> = if !picker.results.is_empty() {
                picker
                    .results
                    .iter()
                    .filter(|a| !a.is_folder)
                    .filter(|a| {
                        query_lower.is_empty()
                            || a.name.to_ascii_lowercase().contains(&query_lower)
                            || a.path.to_ascii_lowercase().contains(&query_lower)
                    })
                    .collect()
            } else {
                state
                    .assets
                    .iter()
                    .filter(|a| !a.is_folder)
                    .filter(|a| {
                        type_lower.is_empty()
                            || type_lower == "object"
                            || a.short_type.to_ascii_lowercase().contains(&type_lower)
                            || a.asset_type.to_ascii_lowercase().contains(&type_lower)
                            || (type_lower == "gameobject"
                                && a.path.to_ascii_lowercase().ends_with(".prefab"))
                    })
                    .filter(|a| {
                        query_lower.is_empty()
                            || a.name.to_ascii_lowercase().contains(&query_lower)
                            || a.path.to_ascii_lowercase().contains(&query_lower)
                    })
                    .take(200)
                    .collect()
            };

            egui::ScrollArea::vertical()
                .id_salt("object_picker_scroll")
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;

                    // None option
                    let none_resp = egui::Frame::NONE
                        .fill(theme.panel_alt)
                        .corner_radius(theme.small_radius())
                        .inner_margin(Margin::symmetric(8, 5))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(
                                RichText::new("None")
                                    .size(11.5)
                                    .italics()
                                    .color(theme.text_2),
                            );
                        })
                        .response
                        .interact(Sense::click());
                    if none_resp.clicked() {
                        picked_value = Some(Value::Null);
                    }

                    // Scene GameObjects when Scene tab is active
                    if is_scene_candidate_type && picker.active_tab == ObjectPickerTab::Scene {
                        let scene_gos = state.all_gameobjects_flat();
                        let matching_gos: Vec<_> = scene_gos
                            .into_iter()
                            .filter(|go| {
                                query_lower.is_empty()
                                    || go.name.to_ascii_lowercase().contains(&query_lower)
                                    || go.path.to_ascii_lowercase().contains(&query_lower)
                            })
                            .filter(|go| {
                                type_lower.is_empty()
                                    || type_lower == "object"
                                    || type_lower == "gameobject"
                                    || type_lower == "transform"
                                    || go.components.iter().any(|c| {
                                        c.short_name.to_ascii_lowercase().contains(&type_lower)
                                            || c.type_name
                                                .to_ascii_lowercase()
                                                .contains(&type_lower)
                                    })
                            })
                            .take(60)
                            .collect();

                        if !matching_gos.is_empty() {
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new("SCENE OBJECTS")
                                    .size(9.5)
                                    .strong()
                                    .color(theme.text_3),
                            );
                            for go in matching_gos {
                                let resp = egui::Frame::NONE
                                    .fill(Color32::TRANSPARENT)
                                    .corner_radius(theme.small_radius())
                                    .inner_margin(Margin::symmetric(8, 4))
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.horizontal(|ui| {
                                            let (ico, col) = if go.is_prefab_instance {
                                                (IconKind::Prefab, theme.sem_prefab)
                                            } else {
                                                (IconKind::Cube, theme.text_2)
                                            };
                                            widgets::icon_widget(ui, 13.0, ico, col);
                                            ui.label(
                                                RichText::new(&go.name)
                                                    .size(11.5)
                                                    .color(theme.text),
                                            );
                                            ui.with_layout(
                                                egui::Layout::right_to_left(egui::Align::Center),
                                                |ui| {
                                                    ui.add(
                                                        egui::Label::new(
                                                            RichText::new(&go.path)
                                                                .size(10.0)
                                                                .color(theme.text_3),
                                                        )
                                                        .truncate(),
                                                    );
                                                },
                                            );
                                        });
                                    })
                                    .response
                                    .interact(Sense::click());
                                if resp.hovered() {
                                    ui.painter().rect_filled(
                                        resp.rect,
                                        theme.small_radius(),
                                        theme.sem_prefab.linear_multiply(0.12),
                                    );
                                }
                                if resp.clicked() {
                                    picked_value = Some(json!(go.id));
                                }
                            }
                        }
                    }

                    // Project Assets when Assets tab is active
                    if picker.active_tab == ObjectPickerTab::Assets {
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(format!("ASSETS ({})", asset_items.len()))
                                .size(9.5)
                                .strong()
                                .color(theme.text_3),
                        );
                        for asset in asset_items {
                            let (ico, col) = widgets::asset_icon_and_color(
                                &asset.asset_type,
                                &asset.path,
                                asset.is_folder,
                                &theme,
                            );
                            let resp = egui::Frame::NONE
                                .fill(Color32::TRANSPARENT)
                                .corner_radius(theme.small_radius())
                                .inner_margin(Margin::symmetric(8, 4))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.horizontal(|ui| {
                                        widgets::icon_widget(ui, 13.0, ico, col);
                                        ui.vertical(|ui| {
                                            ui.spacing_mut().item_spacing.y = 0.0;
                                            ui.label(
                                                RichText::new(&asset.name)
                                                    .size(11.5)
                                                    .color(theme.text),
                                            );
                                            ui.label(
                                                RichText::new(&asset.path)
                                                    .size(9.5)
                                                    .color(theme.text_3),
                                            );
                                        });
                                    });
                                })
                                .response
                                .interact(Sense::click());
                            if resp.hovered() {
                                ui.painter().rect_filled(
                                    resp.rect,
                                    theme.small_radius(),
                                    theme.sem_prefab.linear_multiply(0.12),
                                );
                            }
                            if resp.clicked() {
                                picked_value = Some(json!(asset.path));
                            }
                        }
                    }
                });
        });

    if let Some(val) = picked_value {
        let gui_events = || {
            [crate::imgui_stream::GuiEvent {
                control_id: picker.property_path.clone(),
                kind: "change".into(),
                value: if val.is_null() {
                    Value::Null
                } else {
                    json!({"assetPath": val})
                },
            }]
        };
        match picker.target {
            PickerTarget::Asset(asset_path) => bridge.send_command(
                NativeGuiCommand::AssetPropertySet {
                    path: asset_path,
                    property_path: picker.property_path,
                    value: val,
                    save: true,
                },
                "Assign Asset Reference",
                RefreshFlags::new(false, true, true),
            ),
            PickerTarget::Component(comp_id) => bridge.send_command(
                NativeGuiCommand::PropertySet {
                    target_id: comp_id,
                    property_path: picker.property_path,
                    value: val,
                    undo_group_name: None,
                },
                "Assign Object Reference",
                RefreshFlags::new(false, true, false),
            ),
            PickerTarget::MultiComponent(target_ids) => bridge.send_command(
                NativeGuiCommand::MultiPropertySet {
                    target_ids,
                    property_path: picker.property_path,
                    value: val,
                    undo_group_name: None,
                },
                "Assign Object Reference",
                RefreshFlags::new(false, true, false),
            ),
            PickerTarget::Window(window_id) => {
                bridge.request_native(crate::bridge::NativeGuiRequest::CustomWindowEvents {
                    instance_id: crate::bridge::parse_instance_id_from_handle(&window_id)
                        .unwrap_or(0),
                    window_id,
                    width: 0.0,
                    height: 0.0,
                    events: gui_events().into(),
                })
            }
            PickerTarget::Inspector {
                go_id,
                comp_id,
                extra_instance_ids,
            } => bridge.request_native(crate::bridge::NativeGuiRequest::InspectorCustomGuiEvents {
                go_id,
                instance_id: crate::bridge::parse_instance_id_from_handle(&comp_id).unwrap_or(0),
                extra_instance_ids,
                view_width: state.inspector_body_width.max(120.0),
                comp_id,
                events: gui_events().into(),
            }),
        }
        state.object_picker = None;
        return;
    }

    if !open {
        state.object_picker = None;
        return;
    }

    if trigger_search {
        search_picker(&mut picker, bridge);
    }
    state.object_picker = Some(picker);
}
