//! Asset Inspector header/properties/dependencies view and Renderer Material sub-inspectors.

use crate::{
    bridge::{EditorBridge, NativeGuiCommand, NativeGuiRequest, RefreshFlags},
    panels::{
        asset_inspectors,
        property_drawers::{self, ObjectPingRequest, PropTarget},
    },
    state::{EditorState, SerializedProp},
    theme::Theme,
    widgets::{self, IconKind},
};
use egui::{Margin, RichText, Sense, Stroke, Ui, vec2};
use unbound_runtime::editor_gui_ubi1::{ImporterApplyAction, NativeImporterPayload};

use super::handle_object_ping;

pub(super) fn collect_material_asset_paths(props: &[SerializedProp], out: &mut Vec<String>) {
    for p in props {
        if p.name != "m_Materials" && p.property_path != "m_Materials" {
            continue;
        }
        if let Some(arr) = p.value.as_array() {
            for elem in arr {
                if let Some(path) = elem
                    .get("assetPath")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty() && s.to_ascii_lowercase().ends_with(".mat"))
                {
                    if !out.iter().any(|x| x == path) {
                        out.push(path.to_string());
                    }
                }
            }
        }
    }
}

pub(super) fn show_material_sub_inspector(
    ui: &mut Ui,
    state: &mut EditorState,
    bridge: &EditorBridge,
    theme: &Theme,
    mat_path: &str,
    available_layers: &[(i32, String)],
) {
    let expanded = state.inspector_expanded_materials.contains(mat_path);
    let mat_name = mat_path
        .rsplit('/')
        .next()
        .unwrap_or(mat_path)
        .trim_end_matches(".mat");
    let mut toggle = false;
    let mut select_mat = false;
    let mut trigger_set_shader: Option<String> = None;
    let mut apply_material_data: Option<unbound_runtime::editor_gui_ubi1::NativeImporterData> =
        None;

    let card_avail_w = ui.available_width().max(120.0);
    egui::Frame::NONE
        .fill(theme.panel)
        .stroke(Stroke::new(1.0, theme.border))
        .corner_radius(theme.small_radius())
        .show(ui, |ui| {
            // Subtract 2px for the outer 1px stroke on left & right so the card fits cleanly
            // inside `card_avail_w` without widening the Inspector scroll container.
            let card_inner_w = (card_avail_w - 2.0).max(118.0);
            ui.set_min_width(card_inner_w);
            ui.set_max_width(card_inner_w);
            ui.spacing_mut().item_spacing.y = 0.0;

            egui::Frame::NONE
                .fill(theme.elevated)
                .inner_margin(Margin::symmetric(10, 4))
                .show(ui, |ui| {
                    let hdr_w = (card_inner_w - 20.0).max(100.0);
                    ui.set_min_width(hdr_w);
                    ui.set_max_width(hdr_w);
                    ui.allocate_ui_with_layout(
                        vec2(hdr_w, 20.0),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            ui.set_min_height(20.0);
                            ui.set_max_height(20.0);
                            ui.spacing_mut().item_spacing.x = 6.0;
                            let chev = if expanded {
                                IconKind::ChevronDown
                            } else {
                                IconKind::ChevronRight
                            };
                            let cr = widgets::icon_widget(ui, 12.0, chev, theme.text_3)
                                .interact(Sense::click());
                            widgets::icon_widget(ui, 15.0, IconKind::Material, theme.sem_prefab);
                            let title_max_w = (hdr_w - 104.0).max(40.0);
                            let tr = ui
                                .allocate_ui_with_layout(
                                    vec2(title_max_w, 18.0),
                                    egui::Layout::left_to_right(egui::Align::Center),
                                    |ui| {
                                        ui.set_max_width(title_max_w);
                                        ui.add(
                                            egui::Label::new(
                                                crate::theme::heading(&format!(
                                                    "{mat_name} (Material)"
                                                ))
                                                .color(theme.text),
                                            )
                                            .truncate()
                                            .sense(Sense::click()),
                                        )
                                    },
                                )
                                .inner;
                            if cr.clicked() || tr.clicked() {
                                toggle = true;
                            }
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui.small_button("Select").on_hover_text(mat_path).clicked() {
                                        select_mat = true;
                                    }
                                },
                            );
                        },
                    );
                });

            if expanded {
                egui::Frame::NONE
                    .inner_margin(Margin::symmetric(10, 6))
                    .show(ui, |ui| {
                        let body_w = (card_inner_w - 20.0).max(100.0);
                        ui.set_min_width(body_w);
                        ui.set_max_width(body_w);
                        ui.spacing_mut().item_spacing.y =
                            crate::theme::PROPERTY_PITCH - crate::theme::FIELD_HEIGHT;

                        if state.inspector_debug_mode {
                            if let Some(props) = state.inspector_material_props.get_mut(mat_path) {
                                let target = PropTarget::Asset {
                                    asset_path: mat_path,
                                };
                                for prop in props.iter_mut() {
                                    property_drawers::draw_serialized_prop(
                                        ui,
                                        theme,
                                        prop,
                                        target,
                                        None,
                                        available_layers,
                                        &mut state.object_picker,
                                        &mut state.active_live_drag,
                                        bridge,
                                    );
                                }
                            } else {
                                ui.label(
                                    RichText::new("Loading material properties...")
                                        .size(10.5)
                                        .color(theme.text_3),
                                );
                            }
                        } else if let Some(mut mat_data) =
                            state.inspector_material_assets.remove(mat_path)
                        {
                            let before = mat_data.clone();
                            let picker_open = state
                                .inspector_material_picker_open
                                .entry(mat_path.to_string())
                                .or_insert(false);
                            let picker_search = state
                                .inspector_material_picker_search
                                .entry(mat_path.to_string())
                                .or_default();
                            let use_shader_gui = state
                                .inspector_material_use_shader_gui
                                .entry(mat_path.to_string())
                                .or_insert(false);
                            let mut dispatch_gui_events = Vec::new();
                            if let NativeImporterPayload::Material(ref mut mat) = mat_data.payload {
                                asset_inspectors::show_material_inspector(
                                    ui,
                                    theme,
                                    mat,
                                    &state.shader_catalog,
                                    picker_open,
                                    picker_search,
                                    use_shader_gui,
                                    None,
                                    &mut state.inspector_custom_foldouts,
                                    &state.custom_gui_texture_ids,
                                    &mut trigger_set_shader,
                                    &mut dispatch_gui_events,
                                    mat_path,
                                    bridge,
                                    true,
                                );
                            }
                            if mat_data != before {
                                state.inspector_material_dirty.insert(mat_path.to_string());
                            }
                            let pointer_active = ui.ctx().egui_is_using_pointer()
                                || ui.input(|i| i.pointer.any_down());
                            if state.inspector_material_dirty.contains(mat_path) && !pointer_active
                            {
                                state.inspector_material_dirty.remove(mat_path);
                                apply_material_data = Some(mat_data.clone());
                            }
                            state
                                .inspector_material_assets
                                .insert(mat_path.to_string(), mat_data);
                        } else if let Some(props) = state.inspector_material_props.get_mut(mat_path)
                        {
                            if props.is_empty() {
                                ui.label(
                                    RichText::new("No editable material properties.")
                                        .size(10.5)
                                        .italics()
                                        .color(theme.text_3),
                                );
                            } else {
                                asset_inspectors::show_material_serialized_fallback(
                                    ui,
                                    theme,
                                    mat_path,
                                    props,
                                    available_layers,
                                    &mut state.object_picker,
                                    &mut state.active_live_drag,
                                    bridge,
                                );
                            }
                        } else {
                            ui.label(
                                RichText::new("Loading material properties...")
                                    .size(10.5)
                                    .color(theme.text_3),
                            );
                        }
                    });
            }
        });

    if let Some(shader_name) = trigger_set_shader {
        state.inspector_material_dirty.remove(mat_path);
        state.inspector_material_assets.remove(mat_path);
        bridge.send_command(
            NativeGuiCommand::MaterialSetShader {
                path: mat_path.to_string(),
                shader_name: shader_name.clone(),
            },
            format!("Set Shader {shader_name}"),
            RefreshFlags::new(false, true, false),
        );
        state.project_thumbnails.invalidate_path(mat_path);
    } else if let Some(data) = apply_material_data {
        bridge.send_command(
            NativeGuiCommand::ImporterApply {
                data,
                action: ImporterApplyAction::Apply,
            },
            format!("Edit Material {mat_name}"),
            RefreshFlags::new(false, true, false),
        );
        state.project_thumbnails.invalidate_path(mat_path);
    }

    if toggle {
        if expanded {
            state.inspector_expanded_materials.remove(mat_path);
        } else {
            state
                .inspector_expanded_materials
                .insert(mat_path.to_string());
            bridge.request_native(NativeGuiRequest::ImporterGet {
                path: mat_path.to_string(),
            });
            bridge.request_native(NativeGuiRequest::MaterialProperties {
                path: mat_path.to_string(),
            });
            if state.shader_catalog.is_empty() {
                bridge.request_native(NativeGuiRequest::ShaderListGet);
            }
        }
    }
    if select_mat {
        handle_object_ping(
            state,
            ObjectPingRequest::AssetPath {
                path: mat_path.to_string(),
                name: mat_name.to_string(),
            },
        );
    }
}

pub(super) fn show_asset_inspector(
    ui: &mut Ui,
    state: &mut EditorState,
    bridge: &EditorBridge,
    theme: &Theme,
    asset_path: &str,
) {
    let info = state.inspected_asset_info.clone();
    let short_type = info
        .as_ref()
        .and_then(|v| v.get("shortType").and_then(|s| s.as_str()))
        .or_else(|| {
            state
                .assets
                .iter()
                .find(|a| a.path == asset_path)
                .map(|a| a.short_type.as_str())
        })
        .unwrap_or("Asset")
        .to_string();
    let full_type = info
        .as_ref()
        .and_then(|v| v.get("type").and_then(|s| s.as_str()))
        .unwrap_or(&short_type)
        .to_string();
    let guid = info
        .as_ref()
        .and_then(|v| v.get("guid").and_then(|s| s.as_str()))
        .or_else(|| {
            state
                .assets
                .iter()
                .find(|a| a.path == asset_path)
                .map(|a| a.guid.as_str())
        })
        .unwrap_or("")
        .to_string();
    let importer_type = info
        .as_ref()
        .and_then(|v| v.get("importerType").and_then(|s| s.as_str()))
        .unwrap_or("DefaultImporter")
        .to_string();
    let is_folder = info
        .as_ref()
        .and_then(|v| v.get("isFolder").and_then(|b| b.as_bool()))
        .unwrap_or(false);
    let file_name = asset_path.rsplit('/').next().unwrap_or(asset_path);
    let (ico, col) = widgets::asset_icon_and_color(&full_type, asset_path, is_folder, theme);

    // Header Card
    let card_avail_w = ui.available_width().max(120.0);
    egui::Frame::NONE
        .fill(theme.panel_alt)
        .stroke(Stroke::new(1.0, theme.border))
        .corner_radius(theme.small_radius())
        .inner_margin(Margin::same(10))
        .show(ui, |ui| {
            let inner_w = (card_avail_w - 22.0).max(100.0);
            ui.set_min_width(inner_w);
            ui.set_max_width(inner_w);
            ui.horizontal(|ui| {
                widgets::icon_widget(ui, 20.0, ico, col);
                let title_w = (inner_w - 102.0).max(60.0);
                ui.vertical(|ui| {
                    ui.set_max_width(title_w);
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.add(
                        egui::Label::new(
                            RichText::new(file_name)
                                .size(13.0)
                                .strong()
                                .color(theme.text),
                        )
                        .truncate(),
                    )
                    .on_hover_text(file_name);
                    widgets::pill_badge(
                        ui,
                        theme.elevated,
                        col,
                        theme.border_strong,
                        &short_type,
                        true,
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("Reimport").size(11.0).color(theme.text),
                            )
                            .fill(theme.elevated)
                            .stroke(Stroke::new(1.0, theme.border_strong))
                            .corner_radius(theme.small_radius()),
                        )
                        .clicked()
                    {
                        bridge.send_command(
                            NativeGuiCommand::AssetReimport {
                                path: asset_path.to_string(),
                            },
                            "Reimport Asset",
                            RefreshFlags::new(false, true, true),
                        );
                        state.toast(format!("Reimporting {file_name}"));
                    }
                    if asset_path.to_ascii_lowercase().ends_with(".prefab")
                        && ui
                            .add(
                                egui::Button::new(
                                    RichText::new("Open Prefab")
                                        .size(11.0)
                                        .strong()
                                        .color(theme.sem_prefab),
                                )
                                .fill(theme.sem_prefab_bg)
                                .stroke(Stroke::new(1.0, theme.sem_prefab.linear_multiply(0.6)))
                                .corner_radius(theme.small_radius()),
                            )
                            .on_hover_text("Open Prefab asset in isolated Prefab Stage")
                            .clicked()
                    {
                        crate::app::request_prefab_stage_exit(
                            state,
                            bridge,
                            crate::state::PrefabStageExitAction::OpenPrefab {
                                asset_path: asset_path.to_string(),
                                opened_from_instance_id: None,
                                mode: 1,
                            },
                        );
                    }
                });
            });

            ui.add_space(6.0);
            ui.separator();
            ui.add_space(4.0);

            widgets::property_row(ui, theme, "Path", false, |ui| {
                ui.add(
                    egui::Label::new(
                        RichText::new(asset_path)
                            .size(10.5)
                            .monospace()
                            .color(theme.text_2),
                    )
                    .truncate(),
                )
                .on_hover_text(asset_path);
            });
            widgets::property_row(ui, theme, "GUID", false, |ui| {
                ui.add(
                    egui::Label::new(
                        RichText::new(if guid.is_empty() { "—" } else { &guid })
                            .size(10.5)
                            .monospace()
                            .color(theme.text_3),
                    )
                    .truncate(),
                );
            });
            widgets::property_row(ui, theme, "Importer", false, |ui| {
                let short_imp = importer_type.rsplit('.').next().unwrap_or(&importer_type);
                ui.add(
                    egui::Label::new(RichText::new(short_imp).size(11.0).color(theme.text_2))
                        .truncate(),
                )
                .on_hover_text(&importer_type);
            });
        });

    // Specialized Unity 6000.0 Asset Importer / Material / .asmdef / Script / Prefab / Scene Inspector
    let is_material_asset = asset_path.to_ascii_lowercase().ends_with(".mat");
    let specialized_handled = if state.inspector_debug_mode && is_material_asset {
        false
    } else {
        asset_inspectors::show_specialized_asset_inspector(ui, state, bridge, theme, asset_path)
    };

    // Editable Asset Serialized Properties (fallback for ScriptableObject & generic assets)
    let available_layers = state.available_layers();
    if !specialized_handled && !state.inspected_asset_props.is_empty() {
        let props_card_w = ui.available_width().max(120.0);
        egui::Frame::NONE
            .fill(theme.panel)
            .stroke(Stroke::new(1.0, theme.border))
            .corner_radius(theme.small_radius())
            .inner_margin(Margin::same(10))
            .show(ui, |ui| {
                let inner_w = (props_card_w - 22.0).max(100.0);
                ui.set_min_width(inner_w);
                ui.set_max_width(inner_w);
                if is_material_asset && !state.inspector_debug_mode {
                    asset_inspectors::show_material_serialized_fallback(
                        ui,
                        theme,
                        asset_path,
                        &mut state.inspected_asset_props,
                        &available_layers,
                        &mut state.object_picker,
                        &mut state.active_live_drag,
                        bridge,
                    );
                } else {
                    ui.label(
                        RichText::new("Asset Properties")
                            .size(11.5)
                            .strong()
                            .color(theme.text),
                    );
                    ui.add_space(4.0);
                    let target = PropTarget::Asset { asset_path };
                    for prop in state.inspected_asset_props.iter_mut() {
                        property_drawers::draw_serialized_prop(
                            ui,
                            theme,
                            prop,
                            target,
                            None,
                            &available_layers,
                            &mut state.object_picker,
                            &mut state.active_live_drag,
                            bridge,
                        );
                    }
                }
            });
    }

    // Dependencies List
    let deps: Vec<String> = info
        .as_ref()
        .and_then(|v| v.get("dependencies").and_then(|d| d.as_array()))
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();

    let mut select_dep: Option<String> = None;
    egui::Frame::NONE
        .fill(theme.panel)
        .stroke(Stroke::new(1.0, theme.border))
        .corner_radius(theme.small_radius())
        .inner_margin(Margin::same(10))
        .show(ui, |ui| {
            ui.set_max_width(ui.available_width().max(80.0));
            egui::CollapsingHeader::new(
                RichText::new(format!("Dependencies ({})", deps.len()))
                    .size(11.5)
                    .strong()
                    .color(theme.text),
            )
            .id_salt(("asset_deps", asset_path))
            .default_open(!deps.is_empty() && deps.len() <= 12)
            .show(ui, |ui| {
                if deps.is_empty() {
                    ui.label(
                        RichText::new("No external asset dependencies.")
                            .size(10.5)
                            .color(theme.text_3),
                    );
                } else {
                    for dep in &deps {
                        let (d_ico, d_col) = widgets::asset_icon_and_color("", dep, false, theme);
                        ui.horizontal(|ui| {
                            widgets::icon_widget(ui, 12.0, d_ico, d_col);
                            if ui
                                .add(
                                    egui::Label::new(
                                        RichText::new(dep).size(10.5).color(theme.text_2),
                                    )
                                    .truncate()
                                    .sense(Sense::click()),
                                )
                                .on_hover_text("Click to inspect asset")
                                .clicked()
                            {
                                select_dep = Some(dep.clone());
                            }
                        });
                    }
                }
            });
        });

    if let Some(dep_path) = select_dep {
        state.selected_asset_path = Some(dep_path);
        state.inspector_dirty = true;
    }
}
