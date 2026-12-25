//! Unity `6000.0` Asset Importer Inspectors (`TextureImporter`, `ModelImporter`, `AudioImporter`,
//! `Material` + `ShaderGUI`, `.asmdef`, `.cs`/text scripts, `.prefab`, `.unity` scenes).
//!
//! All reads and writes travel exclusively over binary `UBI1` / `GuiOpCode` native FFI with
//! dirty-tracked `Revert` / `Apply` staging buffers (zero JSON, zero `EditMcpBridge`).

use crate::{
    bridge::{EditorBridge, NativeGuiCommand, NativeGuiRequest, RefreshFlags},
    imgui_stream,
    state::EditorState,
    theme::Theme,
    widgets::{self, IconKind},
};
use egui::{Color32, Margin, Pos2, Rect, RichText, Sense, Stroke, Ui, Vec2};
use unbound_runtime::editor_gui_ubi1::{
    AsmdefData, AudioImporterData, ImporterApplyAction, MaterialAssetData, MaterialShaderPropValue,
    ModelImporterData, NativeImporterPayload, PrefabAssetData, SceneAssetData, ScriptTextData,
    TextureImporterData,
};

/// Returns `true` when the currently edited importer draft differs from the last clean snapshot.
pub fn is_importer_dirty(state: &EditorState, asset_path: &str) -> bool {
    match (
        state.inspected_importer_clean.as_ref(),
        state.inspected_importer_draft.as_ref(),
    ) {
        (Some(clean), Some(draft))
            if clean.asset_path == asset_path && draft.asset_path == asset_path =>
        {
            clean != draft
        }
        _ => false,
    }
}

/// Discards staged edits in `inspected_importer_draft`, restoring the clean snapshot.
pub fn revert_importer_draft(state: &mut EditorState) {
    if let Some(clean) = state.inspected_importer_clean.clone() {
        state.inspected_importer_draft = Some(clean);
    }
}

/// Applies staged edits in `inspected_importer_draft` via binary `UBI1` (`ImporterApply`).
pub fn apply_importer_draft(
    state: &mut EditorState,
    bridge: &EditorBridge,
    action: ImporterApplyAction,
) {
    if let Some(draft) = state.inspected_importer_draft.clone() {
        let label = match action {
            ImporterApplyAction::Apply => "Apply Import Settings",
            ImporterApplyAction::ExtractMaterials => "Extract Materials",
            ImporterApplyAction::ExtractTextures => "Extract Textures",
        };
        let asset_path = draft.asset_path.clone();
        bridge.send_command(
            NativeGuiCommand::ImporterApply {
                data: draft,
                action,
            },
            label,
            RefreshFlags::new(false, true, true),
        );
        state.asset_preview.dirty = true;
        state.project_thumbnails.invalidate_path(&asset_path);
        state.project_sub_assets.remove(&asset_path);
        state.project_sub_assets_in_flight.remove(&asset_path);
    }
}

/// Renders the specialized Unity `6000.0` Asset Importer / Asset Inspector body for `asset_path`.
/// Returns `true` if a specialized inspector handled the asset (so generic fallback properties
/// are not duplicated unnecessarily).
pub fn show_specialized_asset_inspector(
    ui: &mut Ui,
    state: &mut EditorState,
    bridge: &EditorBridge,
    theme: &Theme,
    asset_path: &str,
) -> bool {
    if let Some(err) = state.inspected_importer_error.clone() {
        egui::Frame::NONE
            .fill(theme.sem_err_bg)
            .stroke(Stroke::new(1.0, theme.sem_err.linear_multiply(0.6)))
            .corner_radius(theme.small_radius())
            .inner_margin(Margin::same(8))
            .show(ui, |ui| {
                ui.label(RichText::new(err).size(11.0).color(theme.sem_err));
            });
    }

    let matches_path = state
        .inspected_importer_draft
        .as_ref()
        .is_some_and(|d| d.asset_path == asset_path);
    if !matches_path {
        return false;
    }

    let mut trigger_apply: Option<ImporterApplyAction> = None;

    let mut trigger_set_shader: Option<String> = None;
    let mut trigger_open_scene: Option<&'static str> = None;
    let mut trigger_select_asset: Option<String> = None;

    let Some(mut draft) = state.inspected_importer_draft.take() else {
        return false;
    };
    let main_inst_id = draft.main_asset_instance_id;

    let handled = match &mut draft.payload {
        NativeImporterPayload::Texture(tex) => {
            show_texture_importer(
                ui,
                theme,
                tex,
                &mut state.inspected_importer_platform_tab,
                asset_path,
                bridge,
            );

            true
        }
        NativeImporterPayload::Model(model) => {
            show_model_importer(
                ui,
                theme,
                model,
                &mut state.inspected_model_tab,
                asset_path,
                &mut trigger_apply,
            );

            true
        }
        NativeImporterPayload::Audio(audio) => {
            show_audio_importer(
                ui,
                theme,
                audio,
                &mut state.inspected_importer_platform_tab,
                asset_path,
            );

            true
        }
        NativeImporterPayload::Material(mat) => {
            let custom_gui = state
                .inspected_asset_custom_gui
                .as_ref()
                .filter(|(p, _)| p == asset_path)
                .map(|(_, s)| s);

            let mut dispatch_gui_events = Vec::new();
            let prev_use_shader_gui = state.inspected_material_use_shader_gui;
            state.inspector_body_width = (ui.available_width() - 20.0).max(100.0);
            show_material_inspector(
                ui,
                theme,
                mat,
                &state.shader_catalog,
                &mut state.shader_picker_open,
                &mut state.shader_picker_search,
                &mut state.inspected_material_use_shader_gui,
                custom_gui,
                &mut state.inspector_custom_foldouts,
                &state.custom_gui_texture_ids,
                &mut trigger_set_shader,
                &mut dispatch_gui_events,
                asset_path,
                bridge,
                false,
            );
            let switched_back_to_properties =
                prev_use_shader_gui && !state.inspected_material_use_shader_gui;
            if !dispatch_gui_events.is_empty() && main_inst_id != 0 {
                bridge.request_native(NativeGuiRequest::AssetCustomGuiEvents {
                    path: asset_path.to_string(),
                    instance_id: main_inst_id,
                    view_width: state.inspector_body_width.max(120.0),
                    events: dispatch_gui_events,
                });
                // Keep the structured UBI1 draft synchronized with immediate ShaderGUI edits.
                bridge.request_native(NativeGuiRequest::ImporterGet {
                    path: asset_path.to_string(),
                });
                state.asset_preview.dirty = true;
            } else if switched_back_to_properties {
                bridge.request_native(NativeGuiRequest::ImporterGet {
                    path: asset_path.to_string(),
                });
            }

            true
        }
        NativeImporterPayload::Asmdef(asmdef) => {
            show_asmdef_inspector(ui, theme, asmdef, asset_path);

            true
        }
        NativeImporterPayload::ScriptText(script) => {
            show_script_text_inspector(ui, theme, script, asset_path);
            true
        }
        NativeImporterPayload::PrefabAsset(prefab) => {
            show_prefab_asset_inspector(ui, theme, prefab, asset_path, &mut trigger_select_asset);
            true
        }
        NativeImporterPayload::SceneAsset(scene) => {
            show_scene_asset_inspector(ui, theme, scene, asset_path, &mut trigger_open_scene);
            true
        }
        NativeImporterPayload::Generic => {
            // Render `[CustomEditor]` / `PropertyDrawer` stream for `ScriptableObject` assets.
            if let Some((_, stream)) = state
                .inspected_asset_custom_gui
                .as_ref()
                .filter(|(p, s)| p == asset_path && s.has_custom_editor)
            {
                let mut events = Vec::new();
                card_frame(ui, theme, |ui| {
                    state.inspector_body_width = ui.available_width().max(100.0);
                    let title = stream
                        .editor_type
                        .as_deref()
                        .and_then(|t| t.rsplit('.').next())
                        .unwrap_or("Custom Inspector");
                    ui.label(RichText::new(title).size(11.5).strong().color(theme.text));
                    ui.add_space(4.0);
                    events = imgui_stream::render_gui_stream_with_textures(
                        ui,
                        theme,
                        asset_path,
                        &stream.commands,
                        &mut state.inspector_custom_foldouts,
                        &state.custom_gui_texture_ids,
                    );
                });
                if !events.is_empty() && main_inst_id != 0 {
                    bridge.request_native(NativeGuiRequest::AssetCustomGuiEvents {
                        path: asset_path.to_string(),
                        instance_id: main_inst_id,
                        view_width: state.inspector_body_width.max(120.0),
                        events,
                    });
                }
                true
            } else {
                false
            }
        }
    };

    state.inspected_importer_draft = Some(draft);

    if let Some(action) = trigger_apply {
        apply_importer_draft(state, bridge, action);
    }
    if let Some(shader_name) = trigger_set_shader {
        // Clear any stale dirty draft so the inspector refresh fetches the new shader's properties.
        state.inspected_importer_draft = None;
        state.inspected_importer_clean = None;
        state.inspected_material_use_shader_gui = false;
        bridge.send_command(
            NativeGuiCommand::MaterialSetShader {
                path: asset_path.to_string(),
                shader_name: shader_name.clone(),
            },
            format!("Set Shader {shader_name}"),
            RefreshFlags::new(false, true, false),
        );
        state.asset_preview.dirty = true;
        state.project_thumbnails.invalidate_path(asset_path);
    }
    if let Some(mode) = trigger_open_scene {
        bridge.send_command(
            NativeGuiCommand::SceneOpen {
                path: asset_path.to_string(),
                mode: mode.to_string(),
            },
            "Open Scene",
            RefreshFlags::new(true, true, false),
        );
    }
    if let Some(next_path) = trigger_select_asset {
        state.selected_asset_path = Some(next_path);
        state.inspector_dirty = true;
    }

    handled
}

// ── Shared Layout Helpers ──────────────────────────────────────────────────────────────────────

fn card_frame(ui: &mut Ui, theme: &Theme, body: impl FnOnce(&mut Ui)) {
    let w = ui.available_width().max(120.0);
    egui::Frame::NONE
        .fill(theme.panel)
        .corner_radius(theme.small_radius())
        .inner_margin(Margin::symmetric(4, 6))
        .show(ui, |ui| {
            let inner_w = (w - 8.).max(100.0);
            ui.set_min_width(inner_w);
            ui.set_max_width(inner_w);
            ui.spacing_mut().item_spacing.y = 4.0;
            body(ui);
        });
}

fn enum_combo(
    ui: &mut Ui,
    theme: &Theme,
    id: impl std::hash::Hash + std::fmt::Debug,
    label: &str,
    value: &mut i32,
    options: &[(i32, &str)],
) {
    let selected_text = options
        .iter()
        .find(|(v, _)| *v == *value)
        .map(|(_, s)| *s)
        .unwrap_or("Custom");
    widgets::property_row(ui, theme, label, false, |ui| {
        egui::ComboBox::from_id_salt(id)
            .selected_text(RichText::new(selected_text).size(11.0))
            .width(ui.available_width().max(110.0))
            .show_ui(ui, |ui| {
                for &(opt_val, opt_label) in options {
                    ui.selectable_value(value, opt_val, opt_label);
                }
            });
    });
}

pub(crate) fn has_staged_settings(state: &EditorState, path: &str) -> bool {
    let Some(data) = state
        .inspected_importer_draft
        .as_ref()
        .filter(|d| d.asset_path == path)
    else {
        return false;
    };
    match &data.payload {
        NativeImporterPayload::Material(_) => {
            !(state.inspected_material_use_shader_gui
                && state
                    .inspected_asset_custom_gui
                    .as_ref()
                    .is_some_and(|(p, s)| {
                        p == path && s.has_custom_editor && !s.commands.is_empty()
                    }))
        }
        NativeImporterPayload::Texture(_)
        | NativeImporterPayload::Audio(_)
        | NativeImporterPayload::Model(_)
        | NativeImporterPayload::Asmdef(_) => true,
        _ => false,
    }
}

pub(crate) fn show_revert_apply_bar(
    ui: &mut Ui,
    state: &mut EditorState,
    bridge: &EditorBridge,
    theme: &Theme,
    path: &str,
) {
    let dirty = is_importer_dirty(state, path);
    egui::Frame::NONE
        .fill(theme.chrome)
        .inner_margin(Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.allocate_ui_with_layout(
                egui::vec2(ui.available_width(), crate::theme::FIELD_HEIGHT),
                egui::Layout::right_to_left(egui::Align::Center),
                |ui| {
                    if ui
                        .add_enabled(
                            dirty,
                            widgets::action_button(theme, "Apply").fill(theme.selected_strong),
                        )
                        .clicked()
                    {
                        apply_importer_draft(state, bridge, ImporterApplyAction::Apply);
                    }
                    if ui
                        .add_enabled(dirty, widgets::action_button(theme, "Revert"))
                        .clicked()
                    {
                        revert_importer_draft(state);
                        state.toast("Reverted import settings");
                    }
                    if ui.available_width() > 92. {
                        ui.label(
                            RichText::new(if dirty { "Modified" } else { "Up to date" })
                                .size(12.)
                                .color(if dirty { theme.sem_warn } else { theme.text_3 }),
                        );
                    }
                },
            );
        });
}

fn platform_tab_bar(
    ui: &mut Ui,
    theme: &Theme,
    selected_idx: &mut usize,
    labels: &[&str],
    overridden_flags: &[bool],
) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 3.0;
        for (idx, label) in labels.iter().enumerate() {
            let is_sel = *selected_idx == idx;
            let is_ov = overridden_flags.get(idx).copied().unwrap_or(false);
            let text = if is_ov && idx > 0 {
                format!("{label} *")
            } else {
                (*label).to_string()
            };
            let btn = egui::Button::new(RichText::new(text).size(11.5).strong().color(if is_sel {
                theme.text
            } else {
                theme.text_2
            }))
            .fill(if is_sel {
                theme.selected_strong
            } else {
                theme.elevated
            })
            .stroke(Stroke::new(
                1.0,
                if is_sel {
                    theme.sem_prefab
                } else {
                    theme.border_strong
                },
            ))
            .corner_radius(theme.small_radius());
            if ui.add(btn).clicked() {
                *selected_idx = idx;
            }
        }
    });
}

// ── 1. TextureImporter Inspector ───────────────────────────────────────────────────────────────

const TEXTURE_TYPES: &[(i32, &str)] = &[
    (0, "Default"),
    (1, "Normal map"),
    (2, "Editor GUI and Legacy GUI"),
    (8, "Sprite (2D and UI)"),
    (7, "Cursor"),
    (4, "Cookie"),
    (6, "Lightmap"),
    (10, "Single Channel"),
];

const TEXTURE_SHAPES: &[(i32, &str)] = &[(1, "2D"), (2, "Cube"), (4, "2D Array"), (8, "3D")];

const ALPHA_SOURCES: &[(i32, &str)] = &[
    (0, "None"),
    (1, "Input Texture Alpha"),
    (2, "From Gray Scale"),
];

const NPOT_SCALES: &[(i32, &str)] = &[
    (0, "None"),
    (1, "ToNearest"),
    (2, "ToLarger"),
    (3, "ToSmaller"),
];

const WRAP_MODES: &[(i32, &str)] = &[
    (0, "Repeat"),
    (1, "Clamp"),
    (2, "Mirror"),
    (3, "Mirror Once"),
];

const FILTER_MODES: &[(i32, &str)] = &[(0, "Point (no filter)"), (1, "Bilinear"), (2, "Trilinear")];

const SPRITE_MODES: &[(i32, &str)] = &[(1, "Single"), (2, "Multiple"), (3, "Polygon")];

const SPRITE_MESH_TYPES: &[(i32, &str)] = &[(0, "Full Rect"), (1, "Tight")];

const MAX_TEX_SIZES: &[(i32, &str)] = &[
    (32, "32"),
    (64, "64"),
    (128, "128"),
    (256, "256"),
    (512, "512"),
    (1024, "1024"),
    (2048, "2048"),
    (4096, "4096"),
    (8192, "8192"),
    (16384, "16384"),
];

const RESIZE_ALGORITHMS: &[(i32, &str)] = &[(0, "Mitchell"), (1, "Bilinear")];

const TEX_COMPRESSION: &[(i32, &str)] = &[
    (0, "None"),
    (3, "Low Quality"),
    (1, "Normal Quality"),
    (2, "High Quality"),
];

const TEX_FORMATS: &[(i32, &str)] = &[
    (-1, "Automatic"),
    (4, "RGBA 32 bit"),
    (3, "RGB 24 bit"),
    (1, "Alpha 8"),
    (63, "R 8"),
    (10, "RGB Compressed DXT1"),
    (12, "RGBA Compressed DXT5"),
    (25, "RGBA Compressed BC7"),
    (45, "RGB Compressed ETC2 4 bits"),
    (47, "RGBA Compressed ETC2 8 bits"),
    (48, "RGB(A) Compressed ASTC 4x4"),
    (50, "RGB(A) Compressed ASTC 6x6"),
    (51, "RGB(A) Compressed ASTC 8x8"),
    (17, "RGBA Half"),
];

fn show_texture_importer(
    ui: &mut Ui,
    theme: &Theme,
    tex: &mut TextureImporterData,
    platform_tab: &mut usize,
    asset_path: &str,
    bridge: &EditorBridge,
) {
    card_frame(ui, theme, |ui| {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Texture Import Settings")
                    .size(11.5)
                    .strong()
                    .color(theme.text),
            );
            if tex.source_width > 0 && tex.source_height > 0 {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        RichText::new(format!("{} × {}", tex.source_width, tex.source_height))
                            .size(10.5)
                            .monospace()
                            .color(theme.text_3),
                    );
                });
            }
        });
        ui.add_space(2.0);

        enum_combo(
            ui,
            theme,
            ("tex_type", asset_path),
            "Texture Type",
            &mut tex.texture_type,
            TEXTURE_TYPES,
        );
        enum_combo(
            ui,
            theme,
            ("tex_shape", asset_path),
            "Texture Shape",
            &mut tex.texture_shape,
            TEXTURE_SHAPES,
        );

        ui.separator();

        // Sprite-specific settings (TextureType == 8)
        if tex.texture_type == 8 {
            enum_combo(
                ui,
                theme,
                ("sprite_mode", asset_path),
                "Sprite Mode",
                &mut tex.sprite_import_mode,
                SPRITE_MODES,
            );
            widgets::property_row(ui, theme, "Pixels Per Unit", false, |ui| {
                ui.add(
                    egui::DragValue::new(&mut tex.sprite_pixels_per_unit)
                        .speed(1.0)
                        .range(0.01..=10000.0),
                );
            });
            enum_combo(
                ui,
                theme,
                ("sprite_mesh", asset_path),
                "Mesh Type",
                &mut tex.sprite_mesh_type,
                SPRITE_MESH_TYPES,
            );
            widgets::property_row(ui, theme, "Extrude Edges", false, |ui| {
                let mut ex = tex.sprite_extrude as i32;
                if ui.add(egui::Slider::new(&mut ex, 0..=32)).changed() {
                    tex.sprite_extrude = ex.max(0) as u32;
                }
            });
            widgets::property_row(ui, theme, "Generate Physics Shape", false, |ui| {
                ui.checkbox(&mut tex.sprite_generate_fallback_physics_shape, "");
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if ui
                    .add(widgets::action_button(theme, "Open Sprite Editor"))
                    .clicked()
                {
                    bridge.send_command(
                        NativeGuiCommand::OpenSpriteEditor {
                            asset_path: asset_path.to_string(),
                        },
                        "Open Sprite Editor",
                        RefreshFlags::NONE,
                    );
                }
            });
            ui.separator();
        }

        // Normal Map settings (TextureType == 1)
        if tex.texture_type == 1 {
            widgets::property_row(ui, theme, "Create from Grayscale", false, |ui| {
                ui.checkbox(&mut tex.convert_to_normalmap, "");
            });
            if tex.convert_to_normalmap {
                widgets::property_row(ui, theme, "Bumpiness", false, |ui| {
                    ui.add(egui::Slider::new(&mut tex.heightmap_scale, 0.0..=0.3));
                });
            }
            widgets::property_row(ui, theme, "Flip Green Channel", false, |ui| {
                ui.checkbox(&mut tex.flip_green_channel, "");
            });
            ui.separator();
        }

        widgets::property_row(ui, theme, "sRGB (Color Texture)", false, |ui| {
            ui.checkbox(&mut tex.srgb_texture, "");
        });
        enum_combo(
            ui,
            theme,
            ("tex_alpha_src", asset_path),
            "Alpha Source",
            &mut tex.alpha_source,
            ALPHA_SOURCES,
        );
        widgets::property_row(ui, theme, "Alpha Is Transparency", false, |ui| {
            ui.checkbox(&mut tex.alpha_is_transparency, "");
        });

        ui.separator();

        enum_combo(
            ui,
            theme,
            ("tex_npot", asset_path),
            "Non-Power of 2",
            &mut tex.npot_scale,
            NPOT_SCALES,
        );
        widgets::property_row(ui, theme, "Read/Write", false, |ui| {
            ui.checkbox(&mut tex.is_readable, "");
        });
        widgets::property_row(ui, theme, "Streaming Mipmaps", false, |ui| {
            ui.checkbox(&mut tex.streaming_mipmaps, "");
        });
        widgets::property_row(ui, theme, "Generate Mip Maps", false, |ui| {
            ui.checkbox(&mut tex.mipmap_enabled, "");
        });

        ui.separator();

        let mut wrap_all = tex.wrap_mode_u;
        enum_combo(
            ui,
            theme,
            ("tex_wrap", asset_path),
            "Wrap Mode",
            &mut wrap_all,
            WRAP_MODES,
        );
        if wrap_all != tex.wrap_mode_u {
            tex.wrap_mode_u = wrap_all;
            tex.wrap_mode_v = wrap_all;
            tex.wrap_mode_w = wrap_all;
        }
        enum_combo(
            ui,
            theme,
            ("tex_filter", asset_path),
            "Filter Mode",
            &mut tex.filter_mode,
            FILTER_MODES,
        );
        widgets::property_row(ui, theme, "Aniso Level", false, |ui| {
            ui.add(egui::Slider::new(&mut tex.aniso_level, 0..=16));
        });
    });

    // Platform Overrides Card
    if !tex.platforms.is_empty() {
        ui.add_space(4.0);
        card_frame(ui, theme, |ui| {
            ui.label(
                RichText::new("Platform Overrides")
                    .size(11.0)
                    .strong()
                    .color(theme.text),
            );
            let labels: Vec<&str> = tex
                .platforms
                .iter()
                .map(|p| {
                    if p.platform_name == "DefaultTexturePlatform" {
                        "Default"
                    } else {
                        p.platform_name.as_str()
                    }
                })
                .collect();
            let ovs: Vec<bool> = tex.platforms.iter().map(|p| p.overridden).collect();
            if *platform_tab >= tex.platforms.len() {
                *platform_tab = 0;
            }
            platform_tab_bar(ui, theme, platform_tab, &labels, &ovs);
            ui.add_space(4.0);

            let tab_idx = *platform_tab;
            if let Some(p) = tex.platforms.get_mut(tab_idx) {
                let is_default = p.platform_name == "DefaultTexturePlatform";
                if !is_default {
                    widgets::property_row(
                        ui,
                        theme,
                        &format!("Override for {}", p.platform_name),
                        false,
                        |ui| {
                            ui.checkbox(&mut p.overridden, "");
                        },
                    );
                }
                let editable = is_default || p.overridden;
                ui.add_enabled_ui(editable, |ui| {
                    enum_combo(
                        ui,
                        theme,
                        ("tex_max_size", asset_path, tab_idx),
                        "Max Size",
                        &mut p.max_texture_size,
                        MAX_TEX_SIZES,
                    );
                    enum_combo(
                        ui,
                        theme,
                        ("tex_resize", asset_path, tab_idx),
                        "Resize Algorithm",
                        &mut p.resize_algorithm,
                        RESIZE_ALGORITHMS,
                    );
                    enum_combo(
                        ui,
                        theme,
                        ("tex_format", asset_path, tab_idx),
                        "Format",
                        &mut p.format,
                        TEX_FORMATS,
                    );
                    enum_combo(
                        ui,
                        theme,
                        ("tex_comp", asset_path, tab_idx),
                        "Compression",
                        &mut p.texture_compression,
                        TEX_COMPRESSION,
                    );
                    widgets::property_row(ui, theme, "Use Crunch Compression", false, |ui| {
                        ui.checkbox(&mut p.crunched_compression, "");
                    });
                    if p.crunched_compression {
                        widgets::property_row(ui, theme, "Compressor Quality", false, |ui| {
                            ui.add(egui::Slider::new(&mut p.compression_quality, 0..=100));
                        });
                    }
                });
            }
        });
    }
}

// ── 2. ModelImporter Inspector (4 Tabs: Model | Rig | Animation | Materials) ───────────────────

const MESH_COMPRESSIONS: &[(i32, &str)] = &[(0, "Off"), (1, "Low"), (2, "Medium"), (3, "High")];

const INDEX_FORMATS: &[(i32, &str)] = &[(0, "Auto"), (1, "16 bit"), (2, "32 bit")];

const NORMAL_MODES: &[(i32, &str)] = &[(0, "Import"), (1, "Calculate"), (2, "None")];

const TANGENT_MODES: &[(i32, &str)] = &[
    (0, "Import"),
    (3, "Calculate Mikktspace"),
    (1, "Calculate Legacy"),
    (4, "Calculate Legacy - Split Tangents"),
    (2, "None"),
];

const ANIMATION_TYPES: &[(i32, &str)] =
    &[(0, "None"), (1, "Legacy"), (2, "Generic"), (3, "Humanoid")];

const AVATAR_SETUPS: &[(i32, &str)] = &[
    (0, "No Avatar"),
    (1, "Create From This Model"),
    (2, "Copy From Other Avatar"),
];

const SKIN_WEIGHTS: &[(i32, &str)] = &[(0, "Standard (4 Bones)"), (1, "Custom")];

const ANIM_COMPRESSIONS: &[(i32, &str)] = &[
    (0, "Off"),
    (1, "Keyframe Reduction"),
    (2, "Keyframe Reduction and Compression"),
    (3, "Optimal"),
];

const MAT_CREATION_MODES: &[(i32, &str)] = &[
    (0, "None"),
    (1, "Standard (Legacy)"),
    (2, "Import via MaterialDescription"),
];

const MAT_LOCATIONS: &[(i32, &str)] = &[
    (0, "Use External Materials (Legacy)"),
    (1, "Use Embedded Materials"),
];

const MAT_NAMING: &[(i32, &str)] = &[
    (0, "By Base Texture Name"),
    (1, "From Model's Material"),
    (2, "Model Name + Model's Material"),
];

const MAT_SEARCH: &[(i32, &str)] = &[
    (0, "Local Materials Folder"),
    (1, "Recursive-Up"),
    (2, "Project-Wide"),
];

fn show_model_importer(
    ui: &mut Ui,
    theme: &Theme,
    model: &mut ModelImporterData,
    model_tab: &mut usize,
    asset_path: &str,
    trigger_apply: &mut Option<ImporterApplyAction>,
) {
    card_frame(ui, theme, |ui| {
        if *model_tab > 3 {
            *model_tab = 0;
        }
        platform_tab_bar(
            ui,
            theme,
            model_tab,
            &["Model", "Rig", "Animation", "Materials"],
            &[false; 4],
        );
        ui.separator();

        match *model_tab {
            0 => {
                // Model tab
                ui.label(
                    RichText::new("Scene")
                        .size(10.5)
                        .strong()
                        .color(theme.text_2),
                );
                widgets::property_row(ui, theme, "Scale Factor", false, |ui| {
                    ui.add(
                        egui::DragValue::new(&mut model.global_scale)
                            .speed(0.01)
                            .range(0.0001..=10000.0),
                    );
                });
                widgets::property_row(ui, theme, "Convert Units", false, |ui| {
                    ui.checkbox(&mut model.use_file_scale, "");
                });
                widgets::property_row(ui, theme, "Bake Axis Conversion", false, |ui| {
                    ui.checkbox(&mut model.bake_axis_conversion, "");
                });
                widgets::property_row(ui, theme, "Import BlendShapes", false, |ui| {
                    ui.checkbox(&mut model.import_blend_shapes, "");
                });
                widgets::property_row(ui, theme, "Import Visibility", false, |ui| {
                    ui.checkbox(&mut model.import_visibility, "");
                });
                widgets::property_row(ui, theme, "Import Cameras", false, |ui| {
                    ui.checkbox(&mut model.import_cameras, "");
                });
                widgets::property_row(ui, theme, "Import Lights", false, |ui| {
                    ui.checkbox(&mut model.import_lights, "");
                });

                ui.separator();
                ui.label(
                    RichText::new("Meshes")
                        .size(10.5)
                        .strong()
                        .color(theme.text_2),
                );
                enum_combo(
                    ui,
                    theme,
                    ("mdl_comp", asset_path),
                    "Mesh Compression",
                    &mut model.mesh_compression,
                    MESH_COMPRESSIONS,
                );
                widgets::property_row(ui, theme, "Read/Write", false, |ui| {
                    ui.checkbox(&mut model.is_readable, "");
                });
                widgets::property_row(ui, theme, "Generate Colliders", false, |ui| {
                    ui.checkbox(&mut model.add_collider, "");
                });
                enum_combo(
                    ui,
                    theme,
                    ("mdl_idx_fmt", asset_path),
                    "Index Format",
                    &mut model.index_format,
                    INDEX_FORMATS,
                );
                widgets::property_row(ui, theme, "Weld Vertices", false, |ui| {
                    ui.checkbox(&mut model.weld_vertices, "");
                });
                widgets::property_row(ui, theme, "Keep Quads", false, |ui| {
                    ui.checkbox(&mut model.keep_quads, "");
                });

                ui.separator();
                ui.label(
                    RichText::new("Geometry")
                        .size(10.5)
                        .strong()
                        .color(theme.text_2),
                );
                enum_combo(
                    ui,
                    theme,
                    ("mdl_normals", asset_path),
                    "Normals",
                    &mut model.import_normals,
                    NORMAL_MODES,
                );
                if model.import_normals == 1 {
                    widgets::property_row(ui, theme, "Smoothing Angle", false, |ui| {
                        ui.add(egui::Slider::new(
                            &mut model.normal_smoothing_angle,
                            0.0..=180.0,
                        ));
                    });
                }
                enum_combo(
                    ui,
                    theme,
                    ("mdl_tangents", asset_path),
                    "Tangents",
                    &mut model.import_tangents,
                    TANGENT_MODES,
                );
                widgets::property_row(ui, theme, "Swap UVs", false, |ui| {
                    ui.checkbox(&mut model.swap_uv_channels, "");
                });
                widgets::property_row(ui, theme, "Generate Lightmap UVs", false, |ui| {
                    ui.checkbox(&mut model.generate_secondary_uv, "");
                });
            }
            1 => {
                // Rig tab
                enum_combo(
                    ui,
                    theme,
                    ("mdl_anim_type", asset_path),
                    "Animation Type",
                    &mut model.animation_type,
                    ANIMATION_TYPES,
                );
                if model.animation_type >= 2 {
                    enum_combo(
                        ui,
                        theme,
                        ("mdl_avatar", asset_path),
                        "Avatar Definition",
                        &mut model.avatar_setup,
                        AVATAR_SETUPS,
                    );
                    enum_combo(
                        ui,
                        theme,
                        ("mdl_skin_w", asset_path),
                        "Skin Weights",
                        &mut model.skin_weights,
                        SKIN_WEIGHTS,
                    );
                    if model.skin_weights == 1 {
                        widgets::property_row(ui, theme, "Max Bones/Vertex", false, |ui| {
                            ui.add(egui::Slider::new(&mut model.max_bones_per_vertex, 1..=32));
                        });
                    }
                    widgets::property_row(ui, theme, "Optimize Game Objects", false, |ui| {
                        ui.checkbox(&mut model.optimize_game_objects, "");
                    });
                }
            }
            2 => {
                // Animation tab
                widgets::property_row(ui, theme, "Import Constraints", false, |ui| {
                    ui.checkbox(&mut model.import_constraints, "");
                });
                widgets::property_row(ui, theme, "Import Animation", false, |ui| {
                    ui.checkbox(&mut model.import_animation, "");
                });
                if model.import_animation {
                    widgets::property_row(ui, theme, "Resample Curves", false, |ui| {
                        ui.checkbox(&mut model.resample_curves, "");
                    });
                    enum_combo(
                        ui,
                        theme,
                        ("mdl_anim_comp", asset_path),
                        "Anim. Compression",
                        &mut model.animation_compression,
                        ANIM_COMPRESSIONS,
                    );
                    ui.separator();
                    ui.label(
                        RichText::new(format!("Clips ({})", model.clips.len()))
                            .size(10.5)
                            .strong()
                            .color(theme.text_2),
                    );
                    if model.clips.is_empty() {
                        ui.label(
                            RichText::new("No animation clips found in this model.")
                                .size(10.5)
                                .color(theme.text_3),
                        );
                    } else {
                        for clip in &model.clips {
                            ui.horizontal(|ui| {
                                widgets::icon_widget(
                                    ui,
                                    12.0,
                                    IconKind::Animation,
                                    theme.sem_prefab,
                                );
                                ui.label(RichText::new(&clip.name).size(11.0).color(theme.text));
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if clip.loop_time {
                                            widgets::pill_badge(
                                                ui,
                                                theme.elevated,
                                                theme.sem_ok,
                                                theme.border_strong,
                                                "Loop",
                                                false,
                                            );
                                        }
                                        ui.label(
                                            RichText::new(format!(
                                                "{:.0}..{:.0}",
                                                clip.first_frame, clip.last_frame
                                            ))
                                            .size(10.0)
                                            .monospace()
                                            .color(theme.text_3),
                                        );
                                    },
                                );
                            });
                        }
                    }
                }
            }
            _ => {
                // Materials tab
                enum_combo(
                    ui,
                    theme,
                    ("mdl_mat_mode", asset_path),
                    "Material Creation Mode",
                    &mut model.material_import_mode,
                    MAT_CREATION_MODES,
                );
                if model.material_import_mode != 0 {
                    enum_combo(
                        ui,
                        theme,
                        ("mdl_mat_loc", asset_path),
                        "Location",
                        &mut model.material_location,
                        MAT_LOCATIONS,
                    );
                    enum_combo(
                        ui,
                        theme,
                        ("mdl_mat_name", asset_path),
                        "Naming",
                        &mut model.material_name,
                        MAT_NAMING,
                    );
                    enum_combo(
                        ui,
                        theme,
                        ("mdl_mat_search", asset_path),
                        "Search",
                        &mut model.material_search,
                        MAT_SEARCH,
                    );
                    ui.separator();
                    widgets::property_row(ui, theme, "Extract Folder", false, |ui| {
                        ui.text_edit_singleline(&mut model.extract_folder);
                    });
                    ui.horizontal(|ui| {
                        let has_mats = !model.embedded_materials.is_empty();
                        if ui
                            .add_enabled(
                                has_mats,
                                egui::Button::new(RichText::new("Extract Materials...").size(11.0))
                                    .fill(theme.elevated)
                                    .stroke(Stroke::new(1.0, theme.border_strong))
                                    .corner_radius(theme.small_radius()),
                            )
                            .clicked()
                        {
                            *trigger_apply = Some(ImporterApplyAction::ExtractMaterials);
                        }
                        if ui
                            .add(
                                egui::Button::new(RichText::new("Extract Textures...").size(11.0))
                                    .fill(theme.elevated)
                                    .stroke(Stroke::new(1.0, theme.border_strong))
                                    .corner_radius(theme.small_radius()),
                            )
                            .clicked()
                        {
                            *trigger_apply = Some(ImporterApplyAction::ExtractTextures);
                        }
                    });
                    if !model.embedded_materials.is_empty() {
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(format!(
                                "Embedded Materials ({})",
                                model.embedded_materials.len()
                            ))
                            .size(10.5)
                            .strong()
                            .color(theme.text_2),
                        );
                        for mname in &model.embedded_materials {
                            ui.horizontal(|ui| {
                                widgets::icon_widget(ui, 12.0, IconKind::Material, theme.sem_y);
                                ui.label(RichText::new(mname).size(10.5).color(theme.text));
                            });
                        }
                    }
                }
            }
        }
    });
}

// ── 3. AudioImporter Inspector ─────────────────────────────────────────────────────────────────

const AUDIO_LOAD_TYPES: &[(i32, &str)] = &[
    (0, "Decompress On Load"),
    (1, "Compressed In Memory"),
    (2, "Streaming"),
];

const AUDIO_FORMATS: &[(i32, &str)] = &[
    (0, "PCM"),
    (1, "Vorbis"),
    (2, "ADPCM"),
    (3, "MP3"),
    (7, "AAC"),
];

const AUDIO_SAMPLE_RATE_SETTINGS: &[(i32, &str)] = &[
    (0, "Preserve Sample Rate"),
    (1, "Optimize Sample Rate"),
    (2, "Override Sample Rate"),
];

const AUDIO_SAMPLE_RATES: &[(i32, &str)] = &[
    (8000, "8000 Hz"),
    (11025, "11025 Hz"),
    (22050, "22050 Hz"),
    (44100, "44100 Hz"),
    (48000, "48000 Hz"),
    (96000, "96000 Hz"),
    (192000, "192000 Hz"),
];

fn show_audio_importer(
    ui: &mut Ui,
    theme: &Theme,
    audio: &mut AudioImporterData,
    platform_tab: &mut usize,
    asset_path: &str,
) {
    card_frame(ui, theme, |ui| {
        ui.label(
            RichText::new("Audio Import Settings")
                .size(11.5)
                .strong()
                .color(theme.text),
        );
        widgets::property_row(ui, theme, "Force To Mono", false, |ui| {
            ui.checkbox(&mut audio.force_to_mono, "");
        });
        ui.add_enabled_ui(audio.force_to_mono, |ui| {
            widgets::property_row(ui, theme, "Normalize", false, |ui| {
                ui.checkbox(&mut audio.normalize, "");
            });
        });
        widgets::property_row(ui, theme, "Load In Background", false, |ui| {
            ui.checkbox(&mut audio.load_in_background, "");
        });
        widgets::property_row(ui, theme, "Ambisonic", false, |ui| {
            ui.checkbox(&mut audio.ambisonic, "");
        });
    });

    if !audio.platforms.is_empty() {
        ui.add_space(4.0);
        card_frame(ui, theme, |ui| {
            ui.label(
                RichText::new("Platform Sample Settings")
                    .size(11.0)
                    .strong()
                    .color(theme.text),
            );
            let labels: Vec<&str> = audio
                .platforms
                .iter()
                .map(|p| p.platform_name.as_str())
                .collect();
            let ovs: Vec<bool> = audio.platforms.iter().map(|p| p.overridden).collect();
            if *platform_tab >= audio.platforms.len() {
                *platform_tab = 0;
            }
            platform_tab_bar(ui, theme, platform_tab, &labels, &ovs);
            ui.add_space(4.0);

            let tab_idx = *platform_tab;
            if let Some(p) = audio.platforms.get_mut(tab_idx) {
                let is_default = p.platform_name == "Default";
                if !is_default {
                    widgets::property_row(
                        ui,
                        theme,
                        &format!("Override for {}", p.platform_name),
                        false,
                        |ui| {
                            ui.checkbox(&mut p.overridden, "");
                        },
                    );
                }
                let editable = is_default || p.overridden;
                ui.add_enabled_ui(editable, |ui| {
                    enum_combo(
                        ui,
                        theme,
                        ("aud_load", asset_path, tab_idx),
                        "Load Type",
                        &mut p.load_type,
                        AUDIO_LOAD_TYPES,
                    );
                    if p.load_type != 2 {
                        widgets::property_row(ui, theme, "Preload Audio Data", false, |ui| {
                            ui.checkbox(&mut p.preload_audio_data, "");
                        });
                    }
                    enum_combo(
                        ui,
                        theme,
                        ("aud_fmt", asset_path, tab_idx),
                        "Compression Format",
                        &mut p.compression_format,
                        AUDIO_FORMATS,
                    );
                    if p.compression_format == 1
                        || p.compression_format == 3
                        || p.compression_format == 7
                    {
                        widgets::property_row(ui, theme, "Quality", false, |ui| {
                            let mut q_pct = (p.quality * 100.0).round().clamp(1.0, 100.0) as i32;
                            if ui.add(egui::Slider::new(&mut q_pct, 1..=100)).changed() {
                                p.quality = (q_pct as f32 / 100.0).clamp(0.01, 1.0);
                            }
                        });
                    }
                    enum_combo(
                        ui,
                        theme,
                        ("aud_sr_mode", asset_path, tab_idx),
                        "Sample Rate Setting",
                        &mut p.sample_rate_setting,
                        AUDIO_SAMPLE_RATE_SETTINGS,
                    );
                    if p.sample_rate_setting == 2 {
                        let mut sr = p.sample_rate_override as i32;
                        enum_combo(
                            ui,
                            theme,
                            ("aud_sr_val", asset_path, tab_idx),
                            "Sample Rate",
                            &mut sr,
                            AUDIO_SAMPLE_RATES,
                        );
                        p.sample_rate_override = sr.max(8000) as u32;
                    }
                });
            }
        });
    }
}

// ── 4. Material Inspector + Searchable Shader Picker + ShaderGUI ───────────────────────────────

#[derive(Clone, Copy, PartialEq, Eq)]
enum MaterialPropSection {
    SurfaceOptions,
    SurfaceInputs,
    Advanced,
    Other,
}

fn classify_standard_material_prop(name: &str) -> MaterialPropSection {
    match name {
        "_Surface"
        | "_WorkflowMode"
        | "_Blend"
        | "_Cull"
        | "_AlphaClip"
        | "_Cutoff"
        | "_ReceiveShadows"
        | "_Mode"
        | "_ZWrite"
        | "_SrcBlend"
        | "_DstBlend"
        | "_SrcBlendAlpha"
        | "_DstBlendAlpha"
        | "_RenderFace"
        | "_BlendModePreserveSpecular"
        | "_AlphaToMask" => MaterialPropSection::SurfaceOptions,
        "_BaseMap"
        | "_BaseColor"
        | "_MainTex"
        | "_Color"
        | "_MetallicGlossMap"
        | "_Metallic"
        | "_Smoothness"
        | "_Glossiness"
        | "_GlossMapScale"
        | "_SmoothnessTextureChannel"
        | "_SpecGlossMap"
        | "_SpecColor"
        | "_BumpMap"
        | "_BumpScale"
        | "_ParallaxMap"
        | "_Parallax"
        | "_OcclusionMap"
        | "_OcclusionStrength"
        | "_EmissionMap"
        | "_EmissionColor"
        | "_DetailMask"
        | "_DetailAlbedoMap"
        | "_DetailAlbedoMapScale"
        | "_DetailNormalMap"
        | "_DetailNormalMapScale"
        | "_UVSec"
        | "_ClearCoatMask"
        | "_ClearCoatSmoothness" => MaterialPropSection::SurfaceInputs,
        "_SpecularHighlights"
        | "_EnvironmentReflections"
        | "_QueueOffset"
        | "_GlossyReflections" => MaterialPropSection::Advanced,
        _ => MaterialPropSection::Other,
    }
}

fn is_urp_or_standard_shader(
    shader_name: &str,
    props: &[unbound_runtime::editor_gui_ubi1::MaterialShaderProp],
) -> bool {
    let lower = shader_name.to_ascii_lowercase();
    let known_shader = lower.starts_with("universal render pipeline/")
        || lower == "standard"
        || lower.starts_with("standard ")
        || lower.starts_with("standard/")
        || lower.starts_with("hdrp/")
        || lower.starts_with("legacy shaders/")
        || lower.starts_with("mobile/")
        || lower.starts_with("sprites/")
        || lower.starts_with("particles/");
    if !known_shader {
        return false;
    }
    props.iter().any(|p| {
        matches!(
            classify_standard_material_prop(&p.name),
            MaterialPropSection::SurfaceOptions | MaterialPropSection::SurfaceInputs
        )
    })
}

fn parse_shaderlab_enum_attr(prop_name: &str, attributes: &[String]) -> Option<Vec<(String, i32)>> {
    for attr in attributes {
        if let Some(inner) = attr
            .strip_prefix("KeywordEnum(")
            .and_then(|s| s.strip_suffix(')'))
        {
            let opts: Vec<(String, i32)> = inner
                .split(',')
                .enumerate()
                .map(|(i, s)| (s.trim().to_string(), i as i32))
                .filter(|(s, _)| !s.is_empty())
                .collect();
            if !opts.is_empty() {
                return Some(opts);
            }
        }
        if let Some(inner) = attr.strip_prefix("Enum(").and_then(|s| s.strip_suffix(')')) {
            let parts: Vec<&str> = inner.split(',').map(str::trim).collect();
            if parts.len() >= 2 && parts.len() % 2 == 0 {
                let mut opts = Vec::new();
                let mut valid = true;
                for pair in parts.chunks_exact(2) {
                    if let Ok(v) = pair[1].parse::<i32>() {
                        opts.push((pair[0].to_string(), v));
                    } else {
                        valid = false;
                        break;
                    }
                }
                if valid && !opts.is_empty() {
                    return Some(opts);
                }
            }
        }
    }

    match prop_name {
        "_Surface" => Some(vec![("Opaque".into(), 0), ("Transparent".into(), 1)]),
        "_WorkflowMode" => Some(vec![("Specular".into(), 0), ("Metallic".into(), 1)]),
        "_Blend" => Some(vec![
            ("Alpha".into(), 0),
            ("Premultiply".into(), 1),
            ("Additive".into(), 2),
            ("Multiply".into(), 3),
        ]),
        "_Cull" | "_RenderFace" => Some(vec![
            ("Both".into(), 0),
            ("Back".into(), 1),
            ("Front".into(), 2),
        ]),
        "_Mode" => Some(vec![
            ("Opaque".into(), 0),
            ("Cutout".into(), 1),
            ("Fade".into(), 2),
            ("Transparent".into(), 3),
        ]),
        "_SmoothnessTextureChannel" => Some(vec![
            ("Metallic Alpha".into(), 0),
            ("Albedo Alpha".into(), 1),
        ]),
        _ => None,
    }
}

fn is_material_toggle_prop(prop_name: &str, attributes: &[String]) -> bool {
    attributes
        .iter()
        .any(|a| a.starts_with("Toggle") || a.starts_with("ToggleUI"))
        || matches!(
            prop_name,
            "_AlphaClip"
                | "_ReceiveShadows"
                | "_SpecularHighlights"
                | "_EnvironmentReflections"
                | "_GlossyReflections"
                | "_ZWrite"
        )
}

fn draw_material_foldout(
    ui: &mut Ui,
    theme: &Theme,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    title: &str,
    default_open: bool,
    body: impl FnOnce(&mut Ui),
) {
    let fold_id = egui::Id::NULL.with(("mat_section_fold", id_salt, title));
    let mut open = ui.data_mut(|d| d.get_temp::<bool>(fold_id).unwrap_or(default_open));
    let clicked = ui
        .horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let ico = if open {
                IconKind::ChevronDown
            } else {
                IconKind::ChevronRight
            };
            let chev = widgets::icon_widget(ui, 11.0, ico, theme.text_3).interact(Sense::click());
            let lbl = ui.add(
                egui::Label::new(RichText::new(title).size(11.5).strong().color(theme.text))
                    .sense(Sense::click()),
            );
            chev.clicked() || lbl.clicked()
        })
        .inner;
    if clicked {
        open = !open;
        ui.data_mut(|d| d.insert_temp(fold_id, open));
    }
    if open {
        ui.add_space(2.0);
        ui.indent(fold_id, |ui| {
            ui.spacing_mut().item_spacing.y =
                crate::theme::PROPERTY_PITCH - crate::theme::FIELD_HEIGHT;
            body(ui);
        });
    }
}

fn draw_material_shader_prop(
    ui: &mut Ui,
    theme: &Theme,
    asset_path: &str,
    prop: &mut unbound_runtime::editor_gui_ubi1::MaterialShaderProp,
) {
    const FLAG_NO_SCALE_OFFSET: u32 = 1 << 2;
    const FLAG_HDR: u32 = 1 << 4;

    // Honor ShaderLab [Header(...)] and [Space] attributes
    let mut is_int_range = false;
    for attr in &prop.attributes {
        if let Some(inner) = attr
            .strip_prefix("Header(")
            .and_then(|s| s.strip_suffix(')'))
        {
            ui.add_space(4.0);
            ui.label(
                RichText::new(inner.replace('_', " "))
                    .size(11.0)
                    .strong()
                    .color(theme.text),
            );
        } else if attr.starts_with("Space") {
            ui.add_space(6.0);
        } else if attr.starts_with("IntRange") {
            is_int_range = true;
        }
    }

    let is_toggle = is_material_toggle_prop(&prop.name, &prop.attributes);
    let enum_opts = parse_shaderlab_enum_attr(&prop.name, &prop.attributes);

    let pretty_fallback;
    let label = if prop.display_name.is_empty() {
        pretty_fallback = crate::panels::property_drawers::pretty_prop_label(&prop.name);
        pretty_fallback.as_str()
    } else {
        prop.display_name.as_str()
    };

    match &mut prop.value {
        MaterialShaderPropValue::Color(c) => {
            let is_hdr = (prop.flags & FLAG_HDR) != 0;
            widgets::property_row(ui, theme, label, false, |ui| {
                ui.horizontal(|ui| {
                    let mut srgb = [
                        c[0].clamp(0.0, 1.0),
                        c[1].clamp(0.0, 1.0),
                        c[2].clamp(0.0, 1.0),
                        c[3].clamp(0.0, 1.0),
                    ];
                    if ui.color_edit_button_rgba_unmultiplied(&mut srgb).changed() {
                        *c = srgb;
                    }
                    if is_hdr {
                        widgets::pill_badge(
                            ui,
                            theme.elevated,
                            theme.sem_warn,
                            theme.border_strong,
                            "HDR",
                            false,
                        );
                    }
                });
            });
        }
        MaterialShaderPropValue::Range(val) => {
            let lo = prop.range_min.min(prop.range_max);
            let hi = prop.range_min.max(prop.range_max);
            widgets::property_row(ui, theme, label, false, |ui| {
                if is_int_range {
                    let mut iv = val.round() as i32;
                    let ilo = lo.round() as i32;
                    let ihi = hi.round() as i32;
                    if ui.add(egui::Slider::new(&mut iv, ilo..=ihi)).changed() {
                        *val = iv as f32;
                    }
                } else {
                    ui.add(egui::Slider::new(val, lo..=hi));
                }
            });
        }
        MaterialShaderPropValue::Float(val) => {
            widgets::property_row(ui, theme, label, false, |ui| {
                if let Some(ref opts) = enum_opts {
                    let mut cur = val.round() as i32;
                    let cur_lbl = opts
                        .iter()
                        .find(|(_, v)| *v == cur)
                        .map(|(s, _)| s.as_str())
                        .unwrap_or("Custom");
                    widgets::field_combo(ui, theme, ("mat_enum", asset_path, &prop.name), cur_lbl)
                        .show_ui(ui, |ui| {
                            for (opt_name, opt_val) in opts {
                                if ui.selectable_value(&mut cur, *opt_val, opt_name).changed() {
                                    *val = cur as f32;
                                }
                            }
                        });
                } else if is_toggle {
                    let mut on = *val >= 0.5;
                    if ui.checkbox(&mut on, "").changed() {
                        *val = if on { 1.0 } else { 0.0 };
                    }
                } else {
                    widgets::scalar_drag_f32(ui, theme, val, 0.02, 3);
                }
            });
        }
        MaterialShaderPropValue::Int(val) => {
            widgets::property_row(ui, theme, label, false, |ui| {
                if let Some(ref opts) = enum_opts {
                    let cur_lbl = opts
                        .iter()
                        .find(|(_, v)| *v == *val)
                        .map(|(s, _)| s.as_str())
                        .unwrap_or("Custom");
                    widgets::field_combo(
                        ui,
                        theme,
                        ("mat_int_enum", asset_path, &prop.name),
                        cur_lbl,
                    )
                    .show_ui(ui, |ui| {
                        for (opt_name, opt_val) in opts {
                            ui.selectable_value(val, *opt_val, opt_name);
                        }
                    });
                } else {
                    ui.add(egui::DragValue::new(val).speed(1));
                }
            });
        }
        MaterialShaderPropValue::Vector(v) => {
            widgets::property_row(ui, theme, label, false, |ui| {
                let _ = widgets::vec4_editor_drag(ui, theme, v, 0.05);
            });
        }
        MaterialShaderPropValue::Texture {
            asset_path: tex_path,
            name: tex_name,
            instance_id,
            scale,
            offset,
        } => {
            widgets::property_row(ui, theme, label, false, |ui| {
                let row_w = ui.available_width().max(60.0);
                ui.allocate_ui_with_layout(
                    Vec2::new(row_w, crate::theme::FIELD_HEIGHT),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        let has_tex = !tex_path.is_empty() || *instance_id != 0;
                        widgets::icon_widget(
                            ui,
                            13.0,
                            IconKind::Texture,
                            if has_tex {
                                theme.sem_prefab
                            } else {
                                theme.text_3
                            },
                        );
                        let disp = if !tex_name.is_empty() {
                            tex_name.as_str()
                        } else if !tex_path.is_empty() {
                            tex_path.rsplit('/').next().unwrap_or(tex_path)
                        } else {
                            "None (Texture)"
                        };
                        let clear_w = if has_tex { 20.0 } else { 0.0 };
                        let lbl_w = (ui.available_width() - clear_w).max(24.0);
                        ui.allocate_ui_with_layout(
                            Vec2::new(lbl_w, crate::theme::FIELD_HEIGHT),
                            egui::Layout::left_to_right(egui::Align::Center),
                            |ui| {
                                ui.set_max_width(lbl_w);
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(disp).size(11.0).color(if has_tex {
                                            theme.text
                                        } else {
                                            theme.text_3
                                        }),
                                    )
                                    .truncate(),
                                )
                                .on_hover_text(tex_path.as_str());
                            },
                        );
                        if has_tex
                            && ui
                                .small_button("×")
                                .on_hover_text("Clear texture")
                                .clicked()
                        {
                            tex_path.clear();
                            tex_name.clear();
                            *instance_id = 0;
                        }
                    },
                );
            });
            if (prop.flags & FLAG_NO_SCALE_OFFSET) == 0 {
                widgets::property_row(ui, theme, "  Tiling", false, |ui| {
                    let _ = widgets::vec2_editor_drag(ui, theme, scale, 0.05);
                });
                widgets::property_row(ui, theme, "  Offset", false, |ui| {
                    let _ = widgets::vec2_editor_drag(ui, theme, offset, 0.05);
                });
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn show_material_inspector(
    ui: &mut Ui,
    theme: &Theme,
    mat: &mut MaterialAssetData,
    shader_catalog: &[unbound_runtime::editor_gui_ubi1::NativeShaderInfo],
    picker_open: &mut bool,
    picker_search: &mut String,
    use_shader_gui: &mut bool,
    custom_gui_stream: Option<&crate::imgui_stream::GuiStreamSnapshot>,
    custom_foldouts: &mut std::collections::HashMap<String, bool>,
    custom_textures: &std::collections::HashMap<
        crate::imgui_stream::CustomGuiTextureKey,
        egui::TextureId,
    >,
    trigger_set_shader: &mut Option<String>,
    dispatch_gui_events: &mut Vec<crate::imgui_stream::GuiEvent>,
    asset_path: &str,
    bridge: &EditorBridge,
    embedded: bool,
) {
    let draw_section = |ui: &mut Ui, content: &mut dyn FnMut(&mut Ui)| {
        if embedded {
            content(ui);
        } else {
            card_frame(ui, theme, |ui| content(ui));
        }
    };

    // Shader Selector Header
    draw_section(ui, &mut |ui| {
        widgets::property_row(ui, theme, "Shader", false, |ui| {
            let btn_label = if mat.shader_name.is_empty() {
                "None (Select Shader...)"
            } else {
                mat.shader_name.as_str()
            };
            let btn_w = ui.available_width().max(80.0);
            let (btn_rect, btn_resp) = ui
                .allocate_exact_size(Vec2::new(btn_w, crate::theme::FIELD_HEIGHT), Sense::click());
            let btn_fill = if btn_resp.hovered() || *picker_open {
                theme.hover
            } else {
                theme.input
            };
            ui.painter().rect(
                btn_rect,
                theme.small_radius(),
                btn_fill,
                Stroke::new(1.0, theme.border),
                egui::StrokeKind::Inside,
            );
            let text_clip = Rect::from_min_max(
                Pos2::new(btn_rect.left() + 8.0, btn_rect.top()),
                Pos2::new(
                    (btn_rect.right() - 20.0).max(btn_rect.left() + 8.0),
                    btn_rect.bottom(),
                ),
            );
            let galley = ui.painter().layout_no_wrap(
                btn_label.to_owned(),
                egui::FontId::proportional(crate::theme::FIELD_FONT),
                theme.text,
            );
            ui.painter().with_clip_rect(text_clip).galley(
                Pos2::new(
                    text_clip.left(),
                    btn_rect.center().y - galley.size().y * 0.5,
                ),
                galley,
                theme.text,
            );
            widgets::paint_icon(
                ui.painter(),
                Rect::from_center_size(
                    Pos2::new(btn_rect.right() - 11.0, btn_rect.center().y),
                    Vec2::splat(11.0),
                ),
                IconKind::ChevronDown,
                theme.text_2,
            );
            if btn_resp.on_hover_text(btn_label).clicked() {
                *picker_open = !*picker_open;
                if *picker_open && shader_catalog.is_empty() {
                    bridge.request_native(NativeGuiRequest::ShaderListGet);
                }
            }
        });

        if *picker_open {
            ui.add_space(4.0);
            egui::Frame::NONE
                .fill(theme.panel_alt)
                .stroke(Stroke::new(1.0, theme.border_strong))
                .corner_radius(theme.small_radius())
                .inner_margin(Margin::same(6))
                .show(ui, |ui| {
                    ui.add(
                        egui::TextEdit::singleline(picker_search)
                            .hint_text("Search shaders...")
                            .desired_width(ui.available_width().max(80.0)),
                    );
                    ui.add_space(4.0);
                    let q = picker_search.to_ascii_lowercase();
                    egui::ScrollArea::vertical()
                        .id_salt(("shader_picker_list", asset_path))
                        .max_height(180.0)
                        .show(ui, |ui| {
                            let mut shown = 0usize;
                            for sh in shader_catalog {
                                if sh.hidden && q.is_empty() {
                                    continue;
                                }
                                if !q.is_empty() && !sh.name.to_ascii_lowercase().contains(&q) {
                                    continue;
                                }
                                let selected = sh.name == mat.shader_name;
                                if ui.selectable_label(selected, &sh.name).clicked() {
                                    *trigger_set_shader = Some(sh.name.clone());
                                    *picker_open = false;
                                }
                                shown += 1;
                                if shown >= 120 {
                                    break;
                                }
                            }
                            if shown == 0 {
                                ui.label(
                                    RichText::new("No matching shaders.")
                                        .size(10.5)
                                        .color(theme.text_3),
                                );
                            }
                        });
                });
        }

        // Mode toggle when a MaterialEditor / custom ShaderGUI stream is available
        let has_shader_gui =
            custom_gui_stream.is_some_and(|s| s.has_custom_editor && !s.commands.is_empty());
        if has_shader_gui {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let gui_label = if !mat.custom_shader_gui.is_empty() {
                    format!("ShaderGUI ({})", mat.custom_shader_gui)
                } else {
                    "MaterialEditor Stream".to_string()
                };
                ui.selectable_value(use_shader_gui, false, "Properties");
                ui.selectable_value(use_shader_gui, true, gui_label);
            });
        }
    });

    if !embedded {
        ui.add_space(4.0);
    } else {
        ui.add_space(2.0);
        ui.separator();
        ui.add_space(2.0);
    }

    // Custom ShaderGUI / MaterialEditor stream view
    if *use_shader_gui
        && let Some(stream) = custom_gui_stream
        && stream.has_custom_editor
        && !stream.commands.is_empty()
    {
        draw_section(ui, &mut |ui| {
            let events = imgui_stream::render_gui_stream_with_textures(
                ui,
                theme,
                asset_path,
                &stream.commands,
                custom_foldouts,
                custom_textures,
            );
            dispatch_gui_events.extend(events);
        });
        return;
    }

    // Structured Unity-style ShaderLab Properties
    draw_section(ui, &mut |ui| {
        const FLAG_HIDE: u32 = 1 << 0;
        let use_standard_groups = is_urp_or_standard_shader(&mat.shader_name, &mat.properties);

        if use_standard_groups {
            let has_surface_opts = mat.properties.iter().any(|p| {
                (p.flags & FLAG_HIDE) == 0
                    && classify_standard_material_prop(&p.name)
                        == MaterialPropSection::SurfaceOptions
            });
            let has_surface_inputs = mat.properties.iter().any(|p| {
                (p.flags & FLAG_HIDE) == 0
                    && classify_standard_material_prop(&p.name)
                        == MaterialPropSection::SurfaceInputs
            });
            let has_other = mat.properties.iter().any(|p| {
                (p.flags & FLAG_HIDE) == 0
                    && classify_standard_material_prop(&p.name) == MaterialPropSection::Other
            });

            if has_surface_opts {
                draw_material_foldout(ui, theme, asset_path, "Surface Options", true, |ui| {
                    for prop in &mut mat.properties {
                        if (prop.flags & FLAG_HIDE) == 0
                            && classify_standard_material_prop(&prop.name)
                                == MaterialPropSection::SurfaceOptions
                        {
                            draw_material_shader_prop(ui, theme, asset_path, prop);
                        }
                    }
                });
                ui.add_space(2.0);
            }

            if has_surface_inputs {
                draw_material_foldout(ui, theme, asset_path, "Surface Inputs", true, |ui| {
                    for prop in &mut mat.properties {
                        if (prop.flags & FLAG_HIDE) == 0
                            && classify_standard_material_prop(&prop.name)
                                == MaterialPropSection::SurfaceInputs
                        {
                            draw_material_shader_prop(ui, theme, asset_path, prop);
                        }
                    }
                });
                ui.add_space(2.0);
            }

            if has_other {
                draw_material_foldout(ui, theme, asset_path, "Shader Properties", true, |ui| {
                    for prop in &mut mat.properties {
                        if (prop.flags & FLAG_HIDE) == 0
                            && classify_standard_material_prop(&prop.name)
                                == MaterialPropSection::Other
                        {
                            draw_material_shader_prop(ui, theme, asset_path, prop);
                        }
                    }
                });
                ui.add_space(2.0);
            }
        } else {
            let mut visible_count = 0usize;
            for prop in &mut mat.properties {
                if (prop.flags & FLAG_HIDE) != 0 {
                    continue;
                }
                visible_count += 1;
                draw_material_shader_prop(ui, theme, asset_path, prop);
            }
            if visible_count == 0 {
                ui.label(
                    RichText::new("No visible shader properties.")
                        .size(10.5)
                        .color(theme.text_3),
                );
            }
            ui.add_space(2.0);
        }

        ui.separator();
        ui.add_space(2.0);
        draw_material_foldout(ui, theme, asset_path, "Advanced Options", true, |ui| {
            if use_standard_groups {
                for prop in &mut mat.properties {
                    if (prop.flags & FLAG_HIDE) == 0
                        && classify_standard_material_prop(&prop.name)
                            == MaterialPropSection::Advanced
                    {
                        draw_material_shader_prop(ui, theme, asset_path, prop);
                    }
                }
            }

            let queue_preset = if mat.raw_render_queue < 0 {
                -1
            } else {
                mat.render_queue
            };
            let mut next_preset = queue_preset;
            widgets::property_row(ui, theme, "Render Queue", false, |ui| {
                let row_w = ui.available_width().max(90.0);
                ui.allocate_ui_with_layout(
                    Vec2::new(row_w, crate::theme::FIELD_HEIGHT),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        let combo_w = (row_w - 58.0).max(54.0);
                        egui::ComboBox::from_id_salt(("mat_rq", asset_path))
                            .icon(widgets::combo_arrow)
                            .selected_text(crate::theme::field_text(
                                match queue_preset {
                                    -1 => "From Shader",
                                    1000 => "Background (1000)",
                                    2000 => "Geometry (2000)",
                                    2450 => "AlphaTest (2450)",
                                    3000 => "Transparent (3000)",
                                    4000 => "Overlay (4000)",
                                    _ => "Custom",
                                },
                                theme,
                            ))
                            .width(combo_w)
                            .truncate()
                            .show_ui(ui, |ui| {
                                ui.selectable_value(&mut next_preset, -1, "From Shader");
                                ui.selectable_value(&mut next_preset, 1000, "Background (1000)");
                                ui.selectable_value(&mut next_preset, 2000, "Geometry (2000)");
                                ui.selectable_value(&mut next_preset, 2450, "AlphaTest (2450)");
                                ui.selectable_value(&mut next_preset, 3000, "Transparent (3000)");
                                ui.selectable_value(&mut next_preset, 4000, "Overlay (4000)");
                            });
                        if next_preset != queue_preset {
                            if next_preset < 0 {
                                mat.raw_render_queue = -1;
                                mat.render_queue = mat.shader_render_queue;
                            } else {
                                mat.raw_render_queue = next_preset;
                                mat.render_queue = next_preset;
                            }
                        }
                        let mut q_val = mat.render_queue;
                        if ui
                            .add_sized(
                                Vec2::new(52.0, crate::theme::FIELD_HEIGHT),
                                egui::DragValue::new(&mut q_val).range(0..=5000),
                            )
                            .changed()
                        {
                            mat.render_queue = q_val;
                            mat.raw_render_queue = q_val;
                        }
                    },
                );
            });

            widgets::property_row(ui, theme, "Enable GPU Instancing", false, |ui| {
                ui.checkbox(&mut mat.enable_instancing, "");
            });
            widgets::property_row(ui, theme, "Double Sided GI", false, |ui| {
                ui.checkbox(&mut mat.double_sided_gi, "");
            });
        });
    });
}

/// Clean Unity-style fallback Material renderer when only raw `SerializedProp`s are available
/// (before `NativeImporterData` arrives). Extracts `m_Shader`, `m_SavedProperties`
/// (`m_TexEnvs`, `m_Floats`, `m_Colors`), `m_CustomRenderQueue`, `m_EnableInstancingVariants`,
/// and `m_DoubleSidedGI`, and NEVER dumps raw YAML internals in normal mode.
#[allow(clippy::too_many_arguments)]
pub(crate) fn show_material_serialized_fallback(
    ui: &mut Ui,
    theme: &Theme,
    asset_path: &str,
    props: &mut [crate::state::SerializedProp],
    available_layers: &[(i32, String)],
    object_picker: &mut Option<crate::state::ObjectPickerState>,
    active_live_drag: &mut Option<crate::state::LiveDragUndoState>,
    bridge: &EditorBridge,
) {
    let target = crate::panels::property_drawers::PropTarget::Asset { asset_path };
    if let Some(shader_prop) = props.iter_mut().find(|p| p.name == "m_Shader") {
        crate::panels::property_drawers::draw_serialized_prop_with_label(
            ui,
            theme,
            shader_prop,
            Some("Shader"),
            target,
            None,
            available_layers,
            object_picker,
            active_live_drag,
            bridge,
        );
    }

    // Parse m_SavedProperties (m_TexEnvs / m_Floats / m_Colors) into clean editable rows
    let saved_snapshot = props
        .iter()
        .find(|p| p.name == "m_SavedProperties")
        .map(|p| p.value.clone());
    let mut drew_any_shader_prop = false;

    if let Some(saved) = saved_snapshot {
        ui.add_space(2.0);
        ui.separator();
        ui.add_space(2.0);
        draw_material_foldout(ui, theme, asset_path, "Shader Properties", true, |ui| {
            // Texture slots
            if let Some(tex_arr) = saved.get("m_TexEnvs").and_then(|v| v.as_array()) {
                for (i, entry) in tex_arr.iter().enumerate() {
                    let Some(prop_name) = entry
                        .get("first")
                        .or_else(|| entry.get("name"))
                        .and_then(|v| v.as_str())
                    else {
                        continue;
                    };
                    drew_any_shader_prop = true;
                    let second = entry.get("second").unwrap_or(entry);
                    let tex_name = second
                        .get("m_Texture")
                        .and_then(|t| t.get("name"))
                        .and_then(|s| s.as_str())
                        .filter(|s| !s.is_empty())
                        .unwrap_or("None (Texture)");
                    let label = crate::panels::property_drawers::pretty_prop_label(prop_name);
                    widgets::property_row(ui, theme, &label, false, |ui| {
                        ui.horizontal(|ui| {
                            widgets::icon_widget(
                                ui,
                                13.0,
                                IconKind::Texture,
                                if tex_name != "None (Texture)" {
                                    theme.sem_prefab
                                } else {
                                    theme.text_3
                                },
                            );
                            ui.add(
                                egui::Label::new(RichText::new(tex_name).size(11.0).color(
                                    if tex_name != "None (Texture)" {
                                        theme.text
                                    } else {
                                        theme.text_3
                                    },
                                ))
                                .truncate(),
                            );
                        });
                    });
                    if let Some(scale_v) = second.get("m_Scale") {
                        let mut scale = [
                            scale_v.get("x").and_then(|v| v.as_f64()).unwrap_or(1.0) as f32,
                            scale_v.get("y").and_then(|v| v.as_f64()).unwrap_or(1.0) as f32,
                        ];
                        widgets::property_row(ui, theme, "  Tiling", false, |ui| {
                            let ch = widgets::vec2_editor_drag(ui, theme, &mut scale, 0.05);
                            if ch.changed || ch.stopped {
                                target.commit_drag(
                                    active_live_drag,
                                    bridge,
                                    &format!(
                                        "m_SavedProperties.m_TexEnvs.Array.data[{i}].second.m_Scale"
                                    ),
                                    serde_json::json!({ "x": scale[0], "y": scale[1] }),
                                    &format!("Edit {label} Tiling"),
                                    ch,
                                );
                            }
                        });
                    }
                    if let Some(off_v) = second.get("m_Offset") {
                        let mut offset = [
                            off_v.get("x").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32,
                            off_v.get("y").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32,
                        ];
                        widgets::property_row(ui, theme, "  Offset", false, |ui| {
                            let ch = widgets::vec2_editor_drag(ui, theme, &mut offset, 0.05);
                            if ch.changed || ch.stopped {
                                target.commit_drag(
                                    active_live_drag,
                                    bridge,
                                    &format!("m_SavedProperties.m_TexEnvs.Array.data[{i}].second.m_Offset"),
                                    serde_json::json!({ "x": offset[0], "y": offset[1] }),
                                    &format!("Edit {label} Offset"),
                                    ch,
                                );
                            }
                        });
                    }
                }
            }

            // Colors
            if let Some(col_arr) = saved.get("m_Colors").and_then(|v| v.as_array()) {
                for (i, entry) in col_arr.iter().enumerate() {
                    let Some(prop_name) = entry
                        .get("first")
                        .or_else(|| entry.get("name"))
                        .and_then(|v| v.as_str())
                    else {
                        continue;
                    };
                    drew_any_shader_prop = true;
                    let c = entry.get("second").unwrap_or(entry);
                    let mut rgba = [
                        c.get("r").and_then(|v| v.as_f64()).unwrap_or(1.0) as f32,
                        c.get("g").and_then(|v| v.as_f64()).unwrap_or(1.0) as f32,
                        c.get("b").and_then(|v| v.as_f64()).unwrap_or(1.0) as f32,
                        c.get("a").and_then(|v| v.as_f64()).unwrap_or(1.0) as f32,
                    ];
                    let label = crate::panels::property_drawers::pretty_prop_label(prop_name);
                    widgets::property_row(ui, theme, &label, false, |ui| {
                        if ui.color_edit_button_rgba_unmultiplied(&mut rgba).changed() {
                            target.commit_value(
                                bridge,
                                &format!("m_SavedProperties.m_Colors.Array.data[{i}].second"),
                                serde_json::json!({
                                    "r": rgba[0],
                                    "g": rgba[1],
                                    "b": rgba[2],
                                    "a": rgba[3],
                                }),
                                &format!("Edit {label}"),
                            );
                        }
                    });
                }
            }

            // Floats
            if let Some(flt_arr) = saved.get("m_Floats").and_then(|v| v.as_array()) {
                for (i, entry) in flt_arr.iter().enumerate() {
                    let Some(prop_name) = entry
                        .get("first")
                        .or_else(|| entry.get("name"))
                        .and_then(|v| v.as_str())
                    else {
                        continue;
                    };
                    drew_any_shader_prop = true;
                    let mut val =
                        entry.get("second").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
                    let label = crate::panels::property_drawers::pretty_prop_label(prop_name);
                    widgets::property_row(ui, theme, &label, false, |ui| {
                        let resp = widgets::scalar_drag_f32(ui, theme, &mut val, 0.02, 3);
                        let ch = widgets::DragChange::from_response(&resp);
                        if ch.changed || ch.stopped {
                            target.commit_drag(
                                active_live_drag,
                                bridge,
                                &format!("m_SavedProperties.m_Floats.Array.data[{i}].second"),
                                serde_json::json!(val),
                                &format!("Edit {label}"),
                                ch,
                            );
                        }
                    });
                }
            }

            // Integers
            if let Some(int_arr) = saved.get("m_Ints").and_then(|v| v.as_array()) {
                for (i, entry) in int_arr.iter().enumerate() {
                    let Some(prop_name) = entry
                        .get("first")
                        .or_else(|| entry.get("name"))
                        .and_then(|v| v.as_str())
                    else {
                        continue;
                    };
                    drew_any_shader_prop = true;
                    let mut val = entry.get("second").and_then(|v| v.as_i64()).unwrap_or(0);
                    let label = crate::panels::property_drawers::pretty_prop_label(prop_name);
                    widgets::property_row(ui, theme, &label, false, |ui| {
                        let resp = widgets::scalar_drag_i64(ui, theme, &mut val, 0.5);
                        let ch = widgets::DragChange::from_response(&resp);
                        if ch.changed || ch.stopped {
                            target.commit_drag(
                                active_live_drag,
                                bridge,
                                &format!("m_SavedProperties.m_Ints.Array.data[{i}].second"),
                                serde_json::json!(val),
                                &format!("Edit {label}"),
                                ch,
                            );
                        }
                    });
                }
            }

            if !drew_any_shader_prop {
                ui.label(
                    RichText::new("Loading shader properties...")
                        .size(10.5)
                        .color(theme.text_3),
                );
            }
        });
    }

    // Advanced Options (Render Queue, Enable GPU Instancing, Double Sided GI)
    let has_adv = props.iter().any(|p| {
        matches!(
            p.name.as_str(),
            "m_CustomRenderQueue" | "m_EnableInstancingVariants" | "m_DoubleSidedGI"
        )
    });
    if has_adv {
        ui.add_space(2.0);
        ui.separator();
        ui.add_space(2.0);
        draw_material_foldout(ui, theme, asset_path, "Advanced Options", true, |ui| {
            for (field, label) in [
                ("m_CustomRenderQueue", "Render Queue"),
                ("m_EnableInstancingVariants", "Enable GPU Instancing"),
                ("m_DoubleSidedGI", "Double Sided GI"),
            ] {
                if let Some(prop) = props.iter_mut().find(|p| p.name == field) {
                    crate::panels::property_drawers::draw_serialized_prop_with_label(
                        ui,
                        theme,
                        prop,
                        Some(label),
                        target,
                        None,
                        available_layers,
                        object_picker,
                        active_live_drag,
                        bridge,
                    );
                }
            }
        });
    }
}

// ── 5. Assembly Definition (.asmdef) Inspector ─────────────────────────────────────────────────

const ASMDEF_PLATFORMS: &[&str] = &[
    "Editor",
    "LinuxStandalone64",
    "WindowsStandalone64",
    "OSXUniversal",
    "Android",
    "iOS",
    "WebGL",
];

fn show_asmdef_inspector(ui: &mut Ui, theme: &Theme, asmdef: &mut AsmdefData, asset_path: &str) {
    card_frame(ui, theme, |ui| {
        ui.label(
            RichText::new("Assembly Definition")
                .size(11.5)
                .strong()
                .color(theme.text),
        );
        widgets::property_row(ui, theme, "Name", false, |ui| {
            ui.text_edit_singleline(&mut asmdef.name);
        });
        widgets::property_row(ui, theme, "Root Namespace", false, |ui| {
            ui.text_edit_singleline(&mut asmdef.root_namespace);
        });

        ui.separator();
        widgets::property_row(ui, theme, "Allow 'unsafe' Code", false, |ui| {
            ui.checkbox(&mut asmdef.allow_unsafe_code, "");
        });
        widgets::property_row(ui, theme, "Auto Referenced", false, |ui| {
            ui.checkbox(&mut asmdef.auto_referenced, "");
        });
        widgets::property_row(ui, theme, "Override References", false, |ui| {
            ui.checkbox(&mut asmdef.override_references, "");
        });
        widgets::property_row(ui, theme, "No Engine References", false, |ui| {
            ui.checkbox(&mut asmdef.no_engine_references, "");
        });

        ui.separator();
        editable_string_list(
            ui,
            theme,
            ("asmdef_refs", asset_path),
            "Assembly Definition References",
            &mut asmdef.references,
        );

        ui.separator();
        editable_string_list(
            ui,
            theme,
            ("asmdef_defines", asset_path),
            "Define Constraints",
            &mut asmdef.define_constraints,
        );

        ui.separator();
        ui.label(
            RichText::new("Include Platforms (empty = Any Platform)")
                .size(10.5)
                .strong()
                .color(theme.text_2),
        );
        ui.horizontal_wrapped(|ui| {
            for &plat in ASMDEF_PLATFORMS {
                let mut included = asmdef.include_platforms.iter().any(|p| p == plat);
                if ui.checkbox(&mut included, plat).changed() {
                    if included {
                        asmdef.include_platforms.push(plat.to_string());
                        asmdef.exclude_platforms.retain(|p| p != plat);
                    } else {
                        asmdef.include_platforms.retain(|p| p != plat);
                    }
                }
            }
        });
    });
}

fn editable_string_list(
    ui: &mut Ui,
    theme: &Theme,
    id: impl std::hash::Hash + std::fmt::Debug,
    title: &str,
    items: &mut Vec<String>,
) {
    ui.push_id(id, |ui| {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!("{title} ({})", items.len()))
                    .size(10.5)
                    .strong()
                    .color(theme.text_2),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.small_button("+").clicked() {
                    items.push(String::new());
                }
            });
        });
        let mut remove_idx: Option<usize> = None;
        for (idx, item) in items.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(item)
                        .desired_width((ui.available_width() - 28.0).max(80.0)),
                );
                if ui.small_button("-").clicked() {
                    remove_idx = Some(idx);
                }
            });
        }
        if let Some(idx) = remove_idx {
            items.remove(idx);
        }
    });
}

// ── 6. Script / Shader / Text Source Preview Inspector ─────────────────────────────────────────

fn show_script_text_inspector(
    ui: &mut Ui,
    theme: &Theme,
    script: &ScriptTextData,
    asset_path: &str,
) {
    card_frame(ui, theme, |ui| {
        ui.horizontal(|ui| {
            let title = if script.is_script {
                "Imported Script"
            } else {
                "Source Preview"
            };
            ui.label(RichText::new(title).size(11.5).strong().color(theme.text));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    RichText::new(format!(
                        "{} lines · {}",
                        script.total_lines,
                        format_bytes(script.file_size_bytes)
                    ))
                    .size(10.0)
                    .monospace()
                    .color(theme.text_3),
                );
            });
        });

        ui.add_space(4.0);
        egui::Frame::NONE
            .fill(theme.input)
            .stroke(Stroke::new(1.0, theme.border))
            .corner_radius(theme.small_radius())
            .inner_margin(Margin::same(8))
            .show(ui, |ui| {
                egui::ScrollArea::both()
                    .id_salt(("script_preview", asset_path))
                    .max_height(360.0)
                    .show(ui, |ui| {
                        let job = highlight_source_preview(&script.text_preview, script.is_script);
                        ui.add(egui::Label::new(job).selectable(true));
                        if script.truncated {
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new("... preview truncated at 16 KB ...")
                                    .size(10.0)
                                    .italics()
                                    .color(theme.text_3),
                            );
                        }
                    });
            });
    });
}

fn highlight_source_preview(src: &str, is_csharp: bool) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    let font = egui::FontId::monospace(10.5);
    let col_plain = Color32::from_rgb(214, 220, 228);
    let col_comment = Color32::from_rgb(106, 153, 85);
    let col_preproc = Color32::from_rgb(180, 140, 210);
    let col_kw = Color32::from_rgb(86, 156, 214);

    for (line_idx, line) in src.lines().enumerate() {
        if line_idx > 0 {
            job.append("\n", 0.0, egui::TextFormat::simple(font.clone(), col_plain));
        }
        let trimmed = line.trim_start();
        if trimmed.starts_with("//") {
            job.append(
                line,
                0.0,
                egui::TextFormat::simple(font.clone(), col_comment),
            );
        } else if trimmed.starts_with('#') {
            job.append(
                line,
                0.0,
                egui::TextFormat::simple(font.clone(), col_preproc),
            );
        } else if is_csharp
            && (trimmed.starts_with("using ")
                || trimmed.starts_with("namespace ")
                || trimmed.starts_with("public ")
                || trimmed.starts_with("private ")
                || trimmed.starts_with("protected ")
                || trimmed.starts_with("internal ")
                || trimmed.starts_with("class ")
                || trimmed.starts_with("struct "))
        {
            if let Some(sp) = line.find(|c: char| !c.is_whitespace()) {
                let (indent, rest) = line.split_at(sp);
                if !indent.is_empty() {
                    job.append(
                        indent,
                        0.0,
                        egui::TextFormat::simple(font.clone(), col_plain),
                    );
                }
                if let Some(kw_end) = rest.find(' ') {
                    job.append(
                        &rest[..kw_end],
                        0.0,
                        egui::TextFormat::simple(font.clone(), col_kw),
                    );
                    job.append(
                        &rest[kw_end..],
                        0.0,
                        egui::TextFormat::simple(font.clone(), col_plain),
                    );
                } else {
                    job.append(rest, 0.0, egui::TextFormat::simple(font.clone(), col_plain));
                }
            } else {
                job.append(line, 0.0, egui::TextFormat::simple(font.clone(), col_plain));
            }
        } else {
            job.append(line, 0.0, egui::TextFormat::simple(font.clone(), col_plain));
        }
    }
    job
}

// ── 7. Prefab Asset & Scene Asset Inspectors ───────────────────────────────────────────────────

fn show_prefab_asset_inspector(
    ui: &mut Ui,
    theme: &Theme,
    prefab: &PrefabAssetData,
    _asset_path: &str,
    trigger_select_asset: &mut Option<String>,
) {
    card_frame(ui, theme, |ui| {
        ui.label(
            RichText::new(if prefab.is_variant {
                "Prefab Variant"
            } else {
                "Prefab Asset"
            })
            .size(11.5)
            .strong()
            .color(theme.sem_prefab),
        );
        widgets::property_row(ui, theme, "Root", false, |ui| {
            ui.label(
                RichText::new(&prefab.root_name)
                    .size(11.0)
                    .color(theme.text),
            );
        });
        widgets::property_row(ui, theme, "Child Objects", false, |ui| {
            ui.label(
                RichText::new(prefab.child_count.to_string())
                    .size(11.0)
                    .monospace()
                    .color(theme.text_2),
            );
        });
        if prefab.is_variant && !prefab.base_prefab_path.is_empty() {
            widgets::property_row(ui, theme, "Base Prefab", false, |ui| {
                if ui
                    .add(
                        egui::Label::new(
                            RichText::new(&prefab.base_prefab_path)
                                .size(10.5)
                                .color(theme.sem_prefab),
                        )
                        .truncate()
                        .sense(Sense::click()),
                    )
                    .clicked()
                {
                    *trigger_select_asset = Some(prefab.base_prefab_path.clone());
                }
            });
        }
        if !prefab.root_components.is_empty() {
            ui.separator();
            ui.label(
                RichText::new("Root Components")
                    .size(10.5)
                    .strong()
                    .color(theme.text_2),
            );
            ui.horizontal_wrapped(|ui| {
                for c in &prefab.root_components {
                    widgets::pill_badge(
                        ui,
                        theme.elevated,
                        theme.text,
                        theme.border_strong,
                        c,
                        false,
                    );
                }
            });
        }
    });
}

fn show_scene_asset_inspector(
    ui: &mut Ui,
    theme: &Theme,
    scene: &SceneAssetData,
    _asset_path: &str,
    trigger_open_scene: &mut Option<&'static str>,
) {
    card_frame(ui, theme, |ui| {
        ui.label(
            RichText::new("Scene Asset")
                .size(11.5)
                .strong()
                .color(theme.text),
        );
        widgets::property_row(ui, theme, "Build Settings", false, |ui| {
            if scene.in_build_settings {
                widgets::pill_badge(
                    ui,
                    theme.elevated,
                    theme.sem_ok,
                    theme.border_strong,
                    &format!("Build Index {}", scene.build_index),
                    true,
                );
            } else {
                ui.label(
                    RichText::new("Not in Build Settings")
                        .size(10.5)
                        .color(theme.text_3),
                );
            }
        });
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            if ui
                .add(
                    egui::Button::new(RichText::new("Open Scene").size(11.0).strong())
                        .fill(theme.selected_strong)
                        .corner_radius(theme.small_radius()),
                )
                .clicked()
            {
                *trigger_open_scene = Some("single");
            }
            if ui
                .add(
                    egui::Button::new(RichText::new("Open Additive").size(11.0))
                        .fill(theme.elevated)
                        .stroke(Stroke::new(1.0, theme.border_strong))
                        .corner_radius(theme.small_radius()),
                )
                .clicked()
            {
                *trigger_open_scene = Some("additive");
            }
        });
    });
}

pub fn format_bytes(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.2} MB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{bridge::EditorBridge, theme::ThemePreset};
    use std::sync::Arc;
    use unbound_mcp::SharedState;
    use unbound_runtime::editor_gui_ubi1::NativeImporterData;
    use unbound_runtime::editor_gui_ubi1::{TextureImporterData, TexturePlatformOverride};

    #[test]
    fn importer_dirty_tracking_and_revert_apply_flow() {
        let mut state = EditorState::new(ThemePreset::Noir);
        let bridge = EditorBridge::new(Arc::new(SharedState::new()));

        let clean = NativeImporterData {
            asset_path: "Assets/Tex/Icon.png".into(),
            importer_type: "UnityEditor.TextureImporter".into(),
            guid: "g1".into(),
            main_asset_instance_id: 10,
            payload: NativeImporterPayload::Texture(TextureImporterData {
                texture_type: 0,
                srgb_texture: true,
                platforms: vec![TexturePlatformOverride {
                    platform_name: "DefaultTexturePlatform".into(),
                    max_texture_size: 2048,
                    ..Default::default()
                }],
                ..Default::default()
            }),
        };
        state.inspected_importer_clean = Some(clean.clone());
        state.inspected_importer_draft = Some(clean.clone());
        assert!(!is_importer_dirty(&state, "Assets/Tex/Icon.png"));

        // Edit draft -> dirty
        if let Some(NativeImporterPayload::Texture(t)) = state
            .inspected_importer_draft
            .as_mut()
            .map(|d| &mut d.payload)
        {
            t.srgb_texture = false;
            t.platforms[0].max_texture_size = 512;
        }
        assert!(is_importer_dirty(&state, "Assets/Tex/Icon.png"));

        // Revert restores clean state
        revert_importer_draft(&mut state);
        assert!(!is_importer_dirty(&state, "Assets/Tex/Icon.png"));
        assert_eq!(state.inspected_importer_draft, Some(clean));

        // Edit and Apply queues a typed NativeGuiCommand::ImporterApply (zero JSON)
        if let Some(NativeImporterPayload::Texture(t)) = state
            .inspected_importer_draft
            .as_mut()
            .map(|d| &mut d.payload)
        {
            t.texture_type = 8;
        }
        apply_importer_draft(&mut state, &bridge, ImporterApplyAction::Apply);
        let cmd = bridge
            .pop_native_command()
            .expect("expected ImporterApply command");
        assert!(matches!(
            cmd.command,
            NativeGuiCommand::ImporterApply {
                action: ImporterApplyAction::Apply,
                ..
            }
        ));
        assert!(bridge.pop_native_command().is_none());
    }
}
