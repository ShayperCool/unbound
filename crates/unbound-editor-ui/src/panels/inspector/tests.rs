use super::*;
use crate::{
    bridge::{EditorBridge, NativeGuiCommand, RefreshFlags},
    panels::property_drawers::{
        InspectorDragPayload, commit_coalesced_edit, flags_enum_summary,
        is_drag_compatible_with_object_field,
    },
    state::{
        ComponentCatalogItem, ComponentSummary, EditorState, GameObjectNode, SceneTree,
        SerializedProp, TransformData,
    },
    theme::ThemePreset,
    widgets::{DragChange, drag_scrub_speed_multiplier},
};
use egui::{pos2, vec2};
use serde_json::json;
use std::sync::Arc;
use unbound_mcp::SharedState;

fn make_item(menu_path: &str, type_name: &str, is_script: bool) -> ComponentCatalogItem {
    let (cat, disp) = menu_path
        .rsplit_once('/')
        .map(|(c, d)| (c.to_string(), d.to_string()))
        .unwrap_or_else(|| ("Miscellaneous".into(), menu_path.into()));
    ComponentCatalogItem {
        menu_path: menu_path.into(),
        category: cat,
        display_name: disp,
        type_name: type_name.into(),
        full_name: if is_script {
            type_name.into()
        } else {
            format!("UnityEngine.{type_name}")
        },
        is_script,
        order: 0,
    }
}

#[test]
fn add_component_fuzzy_ranking_and_keyboard_nav() {
    let box_col = make_item("Physics/BoxCollider", "BoxCollider", false);
    let mesh_col = make_item("Physics/MeshCollider", "MeshCollider", false);
    let mesh_ren = make_item("Rendering/MeshRenderer", "MeshRenderer", false);
    let hero_script = make_item("Gameplay/HeroController", "HeroController", true);

    let exact = fuzzy_score_component("BoxCollider", &box_col).unwrap();
    let prefix = fuzzy_score_component("Box", &box_col).unwrap();
    let camel = fuzzy_score_component("bc", &box_col).unwrap();
    let sub = fuzzy_score_component("Collider", &box_col).unwrap();
    let fuzzy = fuzzy_score_component("bldr", &box_col).unwrap();

    assert!(exact > prefix);
    assert!(prefix > camel);
    assert!(camel > sub);
    assert!(sub > fuzzy);
    assert!(fuzzy_score_component("zzz", &box_col).is_none());
    assert!(fuzzy_score_component("mr", &mesh_ren).is_some());
    assert!(fuzzy_score_component("hc", &hero_script).is_some());
    assert!(
        fuzzy_score_component("Mesh", &mesh_col).unwrap()
            > fuzzy_score_component("Mesh", &box_col).unwrap_or(0)
    );

    let mut idx = 0usize;
    assert_eq!(
        step_popup_keyboard_nav(&mut idx, 3, false, true, false, false),
        PopupKeyAction::None
    );
    assert_eq!(idx, 1);
    assert_eq!(
        step_popup_keyboard_nav(&mut idx, 3, true, false, false, false),
        PopupKeyAction::None
    );
    assert_eq!(idx, 0);
    // Up from 0 wraps to last item
    assert_eq!(
        step_popup_keyboard_nav(&mut idx, 3, true, false, false, false),
        PopupKeyAction::None
    );
    assert_eq!(idx, 2);
    assert_eq!(
        step_popup_keyboard_nav(&mut idx, 3, false, false, true, false),
        PopupKeyAction::Select(2)
    );
    assert_eq!(
        step_popup_keyboard_nav(&mut idx, 3, false, false, false, true),
        PopupKeyAction::Close
    );
}

#[test]
fn drag_scrub_modifiers_and_single_undo_coalescing() {
    assert_eq!(drag_scrub_speed_multiplier(egui::Modifiers::NONE), 1.0);
    assert_eq!(drag_scrub_speed_multiplier(egui::Modifiers::SHIFT), 5.0);
    assert_eq!(drag_scrub_speed_multiplier(egui::Modifiers::ALT), 0.1);
    assert_eq!(drag_scrub_speed_multiplier(egui::Modifiers::CTRL), 0.1);

    let shared = Arc::new(SharedState::new());
    let bridge = EditorBridge::new(shared);
    let mut live_drag = None;

    // 3 drag updates -> 1 UndoBeginGroup + 1 coalesced MultiPropertySet
    for v in [1.0f32, 2.0, 3.0] {
        commit_coalesced_edit(
            &mut live_drag,
            &bridge,
            "prop::c1::m_Intensity",
            "Edit Intensity",
            NativeGuiCommand::MultiPropertySet {
                target_ids: vec!["comp:1:10".into(), "comp:1:20".into()],
                property_path: "m_Intensity".into(),
                value: json!(v),
                undo_group_name: None,
            },
            DragChange {
                changed: true,
                dragging: true,
                stopped: false,
            },
            RefreshFlags::INSPECTOR,
        );
    }
    // Release -> final coalesced write + 1 UndoEndGroup { collapse: true }
    commit_coalesced_edit(
        &mut live_drag,
        &bridge,
        "prop::c1::m_Intensity",
        "Edit Intensity",
        NativeGuiCommand::MultiPropertySet {
            target_ids: vec!["comp:1:10".into(), "comp:1:20".into()],
            property_path: "m_Intensity".into(),
            value: json!(3.5f32),
            undo_group_name: None,
        },
        DragChange {
            changed: false,
            dragging: false,
            stopped: true,
        },
        RefreshFlags::INSPECTOR,
    );
    assert!(live_drag.is_none());

    let mut cmds = Vec::new();
    while let Some(c) = bridge.pop_native_command() {
        cmds.push(c.command);
    }
    assert_eq!(cmds.len(), 3);
    assert!(matches!(cmds[0], NativeGuiCommand::UndoBeginGroup { .. }));
    assert!(matches!(
        &cmds[1],
        NativeGuiCommand::MultiPropertySet { value, .. } if value.as_f64() == Some(3.5)
    ));
    assert!(matches!(
        cmds[2],
        NativeGuiCommand::UndoEndGroup { collapse: true }
    ));
}

#[test]
fn object_field_drag_compatibility_and_flags_and_static_bitmask() {
    let mat_drag = InspectorDragPayload::ProjectAsset {
        path: "Assets/Mats/Metal.mat".into(),
        asset_type: "UnityEngine.Material".into(),
        short_type: "Material".into(),
    };
    assert!(is_drag_compatible_with_object_field(&mat_drag, "Material"));
    assert!(is_drag_compatible_with_object_field(&mat_drag, "Object"));
    assert!(!is_drag_compatible_with_object_field(
        &mat_drag,
        "AudioClip"
    ));

    let go_drag = InspectorDragPayload::HierarchyObject {
        id: "go:1:100".into(),
        name: "Player".into(),
        component_short_names: vec!["Transform".into(), "BoxCollider".into(), "Light".into()],
        component_full_names: vec![
            "UnityEngine.Transform".into(),
            "UnityEngine.BoxCollider".into(),
            "UnityEngine.Light".into(),
        ],
    };
    assert!(is_drag_compatible_with_object_field(&go_drag, "GameObject"));
    assert!(is_drag_compatible_with_object_field(&go_drag, "Transform"));
    assert!(is_drag_compatible_with_object_field(&go_drag, "Collider"));
    assert!(is_drag_compatible_with_object_field(&go_drag, "Light"));
    assert!(!is_drag_compatible_with_object_field(&go_drag, "Camera"));

    // StaticEditorFlags toggle masks (off -> set, mixed -> set, all on -> clear)
    assert_eq!(static_editor_flags_toggle_masks(0, 0, 1), (1, 0));
    assert_eq!(static_editor_flags_toggle_masks(0, 1, 1), (1, 0));
    assert_eq!(static_editor_flags_toggle_masks(1 | 4, 1 | 4, 1), (0, 1));

    // [Flags] enum summary
    let names: Vec<String> = ["Jump", "Dash", "Glide"]
        .iter()
        .map(|s| (*s).into())
        .collect();
    let vals = [1i64, 2, 4];
    assert_eq!(flags_enum_summary(0, &names, &vals), "Nothing");
    assert_eq!(flags_enum_summary(2, &names, &vals), "Dash");
    assert_eq!(flags_enum_summary(1 | 4, &names, &vals), "Mixed...");
    assert_eq!(flags_enum_summary(1 | 2 | 4, &names, &vals), "Everything");
    assert_eq!(flags_enum_summary(-1, &names, &vals), "Everything");
}

#[test]
fn multi_object_shared_components_and_mixed_value_rendering() {
    let mut go_a = GameObjectNode {
        id: "go:1:1".into(),
        instance_id: 1,
        name: "CubeA".into(),
        active_self: true,
        active_in_hierarchy: true,
        tag: "Player".into(),
        layer: 0,
        components: vec![
            ComponentSummary {
                id: "comp:1:10".into(),
                type_name: "UnityEngine.Transform".into(),
                short_name: "Transform".into(),
                enabled: None,
            },
            ComponentSummary {
                id: "comp:1:11".into(),
                type_name: "UnityEngine.Light".into(),
                short_name: "Light".into(),
                enabled: Some(true),
            },
            ComponentSummary {
                id: "comp:1:12".into(),
                type_name: "UnityEngine.BoxCollider".into(),
                short_name: "BoxCollider".into(),
                enabled: Some(true),
            },
        ],
        ..Default::default()
    };
    let go_b = GameObjectNode {
        id: "go:1:2".into(),
        instance_id: 2,
        name: "CubeB".into(),
        active_self: false,
        active_in_hierarchy: false,
        tag: "Untagged".into(),
        layer: 5,
        components: vec![
            ComponentSummary {
                id: "comp:1:20".into(),
                type_name: "UnityEngine.Transform".into(),
                short_name: "Transform".into(),
                enabled: None,
            },
            ComponentSummary {
                id: "comp:1:21".into(),
                type_name: "UnityEngine.Light".into(),
                short_name: "Light".into(),
                enabled: Some(false),
            },
        ],
        ..Default::default()
    };

    let pair = [go_a.clone(), go_b.clone()];
    let shared = collect_shared_component_groups(&pair);
    assert_eq!(shared.len(), 2); // Transform + Light (BoxCollider not on go_b)
    assert_eq!(shared[1].primary.short_name, "Light");
    assert_eq!(shared[1].comp_ids, vec!["comp:1:11", "comp:1:21"]);
    assert_eq!(shared[1].enabled_state, EnabledGroupState::Mixed);

    // Render full Inspector with multi-object mixed values + UBP2 rich attributes in headless egui
    let shared_state = Arc::new(SharedState::new());
    let bridge = EditorBridge::new(shared_state);
    let mut state = EditorState::new(ThemePreset::Noir);
    go_a.components[1].short_name = "Light".into();
    state.scenes = vec![SceneTree {
        name: "Test".into(),
        is_loaded: true,
        is_active: true,
        roots: vec![go_a, go_b],
        ..Default::default()
    }];
    state.selected_ids = vec!["go:1:1".into(), "go:1:2".into()];
    state.active_selection_id = Some("go:1:1".into());
    state.inspected_transform = Some(TransformData {
        go_id: "go:1:1".into(),
        local_position: [1.0, 2.0, 3.0],
        local_scale: [1.0, 1.0, 1.0],
        pos_mixed: 0b010, // Y differs
        static_flags_and: 1,
        static_flags_or: 5, // BatchingStatic mixed
        ..Default::default()
    });
    state.inspected_component_props.insert(
        "comp:1:11".into(),
        vec![
            SerializedProp {
                property_path: "m_Intensity".into(),
                name: "m_Intensity".into(),
                property_type: "Float".into(),
                type_name: "float".into(),
                has_multiple_different_values: true,
                headers: vec!["Lighting".into()],
                space_height: Some(8.0),
                tooltip: Some("Brightness".into()),
                range: Some((0.0, 10.0)),
                value: json!(2.0),
                ..Default::default()
            },
            SerializedProp {
                property_path: "m_Flags".into(),
                name: "m_Flags".into(),
                property_type: "Enum".into(),
                type_name: "FlagsEnum".into(),
                is_flags_enum: true,
                value: json!({
                    "index": 0,
                    "value": 5,
                    "name": "A",
                    "enumNames": ["A", "B", "C"],
                    "enumValues": [1, 2, 4]
                }),
                ..Default::default()
            },
            SerializedProp {
                property_path: "m_Notes".into(),
                name: "m_Notes".into(),
                property_type: "String".into(),
                type_name: "string".into(),
                text_area: Some((2, 4)),
                value: json!("Line 1\nLine 2"),
                ..Default::default()
            },
        ],
    );

    let ctx = egui::Context::default();
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            pos2(0.0, 0.0),
            vec2(360.0, 720.0),
        )),
        ..Default::default()
    };
    let mut out = ctx.run_ui(raw, |ui| {
        show(ui, &mut state, &bridge);
    });
    out.textures_delta.clear();
    assert!(!out.shapes.is_empty());

    // Also render in Debug mode to verify Debug metadata & raw fields render cleanly
    state.inspector_debug_mode = true;
    let mut out_debug = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                pos2(0.0, 0.0),
                vec2(360.0, 720.0),
            )),
            ..Default::default()
        },
        |ui| {
            show(ui, &mut state, &bridge);
        },
    );
    out_debug.textures_delta.clear();
    assert!(!out_debug.shapes.is_empty());
}

fn collect_header_rects(
    shapes: &[egui::epaint::ClippedShape],
    header_fill: egui::Color32,
) -> Vec<egui::Rect> {
    let mut rects: Vec<egui::Rect> = shapes
        .iter()
        .filter_map(|cs| match &cs.shape {
            egui::Shape::Rect(r)
                if r.fill == header_fill
                    && r.rect.width() >= 260.0
                    && r.rect.height() >= 22.0
                    && r.rect.height() <= 36.0 =>
            {
                Some(r.rect)
            }
            _ => None,
        })
        .collect();
    rects.sort_by(|a, b| a.min.y.total_cmp(&b.min.y));
    rects
}

fn collect_texts(shapes: &[egui::epaint::ClippedShape]) -> Vec<(String, egui::Rect)> {
    shapes
        .iter()
        .filter_map(|cs| match &cs.shape {
            egui::Shape::Text(t) => Some((
                t.galley.text().to_string(),
                egui::Rect::from_min_size(t.pos, t.galley.size()),
            )),
            _ => None,
        })
        .collect()
}

fn make_skinned_inspector_state() -> (EditorState, Arc<EditorBridge>) {
    let shared_state = Arc::new(SharedState::new());
    let bridge = EditorBridge::new(shared_state);
    let mut state = EditorState::new(ThemePreset::Noir);
    let hero = GameObjectNode {
        id: "go:1:10".into(),
        instance_id: 10,
        name: "HeroCharacter".into(),
        active_self: true,
        active_in_hierarchy: true,
        tag: "Player".into(),
        layer: 0,
        components: vec![
            ComponentSummary {
                id: "comp:1:100".into(),
                type_name: "UnityEngine.Transform".into(),
                short_name: "Transform".into(),
                enabled: None,
            },
            ComponentSummary {
                id: "comp:1:101".into(),
                type_name: "UnityEngine.SkinnedMeshRenderer".into(),
                short_name: "SkinnedMeshRenderer".into(),
                enabled: Some(true),
            },
            ComponentSummary {
                id: "comp:1:102".into(),
                type_name: "UnityEngine.BoxCollider".into(),
                short_name: "BoxCollider".into(),
                enabled: Some(true),
            },
        ],
        ..Default::default()
    };
    state.scenes = vec![SceneTree {
        name: "Main".into(),
        is_loaded: true,
        is_active: true,
        roots: vec![hero],
        ..Default::default()
    }];
    state.selected_ids = vec!["go:1:10".into()];
    state.active_selection_id = Some("go:1:10".into());
    state.inspected_transform = Some(TransformData {
        go_id: "go:1:10".into(),
        local_position: [0.0, 0.0, 0.0],
        local_euler_angles: [0.0, 0.0, 0.0],
        local_scale: [1.0, 1.0, 1.0],
        ..Default::default()
    });
    state.inspected_component_props.insert(
        "comp:1:101".into(),
        vec![
            SerializedProp {
                property_path: "m_AABB".into(),
                name: "m_AABB".into(),
                property_type: "Bounds".into(),
                type_name: "Bounds".into(),
                value: json!({
                    "center": { "x": 0.0, "y": 0.9, "z": 0.0 },
                    "size": { "x": 0.8, "y": 1.8, "z": 0.6 }
                }),
                ..Default::default()
            },
            SerializedProp {
                property_path: "m_Quality".into(),
                name: "m_Quality".into(),
                property_type: "Enum".into(),
                type_name: "SkinQuality".into(),
                value: json!({ "index": 3, "value": 4 }),
                ..Default::default()
            },
            SerializedProp {
                property_path: "m_UpdateWhenOffscreen".into(),
                name: "m_UpdateWhenOffscreen".into(),
                property_type: "Boolean".into(),
                type_name: "bool".into(),
                value: json!(false),
                ..Default::default()
            },
            SerializedProp {
                property_path: "m_Mesh".into(),
                name: "m_Mesh".into(),
                property_type: "ObjectReference".into(),
                type_name: "PPtr<$Mesh>".into(),
                value: json!({ "instanceId": 200, "name": "Hero_Mesh" }),
                ..Default::default()
            },
            SerializedProp {
                property_path: "m_RootBone".into(),
                name: "m_RootBone".into(),
                property_type: "ObjectReference".into(),
                type_name: "PPtr<$Transform>".into(),
                value: json!({ "instanceId": 201, "name": "Root_Jnt" }),
                ..Default::default()
            },
            SerializedProp {
                property_path: "m_Materials".into(),
                name: "m_Materials".into(),
                property_type: "Array".into(),
                type_name: "Material[]".into(),
                value: json!([{
                    "instanceId": 300,
                    "name": "HeroBody",
                    "assetPath": "Assets/Materials/HeroBody.mat"
                }]),
                ..Default::default()
            },
        ],
    );
    state.inspected_component_props.insert(
        "comp:1:102".into(),
        vec![
            SerializedProp {
                property_path: "m_IsTrigger".into(),
                name: "m_IsTrigger".into(),
                property_type: "Boolean".into(),
                type_name: "bool".into(),
                value: json!(false),
                ..Default::default()
            },
            SerializedProp {
                property_path: "m_Center".into(),
                name: "m_Center".into(),
                property_type: "Vector3".into(),
                type_name: "Vector3".into(),
                value: json!({ "x": 0.0, "y": 0.9, "z": 0.0 }),
                ..Default::default()
            },
            SerializedProp {
                property_path: "m_Size".into(),
                name: "m_Size".into(),
                property_type: "Vector3".into(),
                type_name: "Vector3".into(),
                value: json!({ "x": 0.8, "y": 1.8, "z": 0.6 }),
                ..Default::default()
            },
        ],
    );
    (state, bridge)
}

#[test]
fn component_and_material_headers_have_zero_pixel_jitter_on_toggle() {
    let (mut state, bridge) = make_skinned_inspector_state();
    let header_fill = state.theme.elevated;
    let ctx = egui::Context::default();
    state.theme.apply_to_egui(&ctx);

    let run_once = |state: &mut EditorState| -> egui::FullOutput {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                pos2(0.0, 0.0),
                vec2(360.0, 1200.0),
            )),
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| {
            show(ui, state, &bridge);
        });
        out.textures_delta.clear();
        out
    };

    // Warmup frame so egui stabilizes layout state, then capture expanded baseline
    let _ = run_once(&mut state);
    let expanded_out = run_once(&mut state);
    let expanded_hdrs = collect_header_rects(&expanded_out.shapes, header_fill);
    assert_eq!(
        expanded_hdrs.len(),
        4,
        "expected 4 headers (Transform, SkinnedMeshRenderer, BoxCollider, Material): {expanded_hdrs:?}"
    );

    // Collapse SkinnedMeshRenderer: Transform (0) and SkinnedMeshRenderer (1) headers MUST NOT move by even 0.01px!
    state.inspector_collapsed_comps.insert("comp:1:101".into());
    let _ = run_once(&mut state);
    let collapsed_out = run_once(&mut state);
    let collapsed_hdrs = collect_header_rects(&collapsed_out.shapes, header_fill);
    assert_eq!(collapsed_hdrs.len(), 4);

    for idx in [0usize, 1usize] {
        let a = expanded_hdrs[idx];
        let b = collapsed_hdrs[idx];
        assert_eq!(
            (a.min.x, a.min.y, a.max.x, a.max.y),
            (b.min.x, b.min.y, b.max.x, b.max.y),
            "header {idx} jittered on collapse: expanded={a:?} vs collapsed={b:?}"
        );
    }
    // Stacked cards below also keep exact width & height (0.0 px horizontal/height jitter)
    for idx in [2usize, 3usize] {
        let a = expanded_hdrs[idx];
        let b = collapsed_hdrs[idx];
        assert_eq!(a.min.x, b.min.x, "header {idx} min.x jitter");
        assert_eq!(a.max.x, b.max.x, "header {idx} max.x jitter");
        assert_eq!(a.height(), b.height(), "header {idx} height jitter");
    }

    // Re-expand SkinnedMeshRenderer: all 4 headers MUST return to exact 0.0 px delta
    state.inspector_collapsed_comps.remove("comp:1:101");
    let _ = run_once(&mut state);
    let reexpanded_out = run_once(&mut state);
    let reexpanded_hdrs = collect_header_rects(&reexpanded_out.shapes, header_fill);
    assert_eq!(expanded_hdrs, reexpanded_hdrs);

    // Expand embedded Material sub-inspector: header 3 MUST keep 0.0 px delta in all 4 coords
    // and its Select button must stay strictly inside the card width (no right-edge clipping)
    let mat_path = "Assets/Materials/HeroBody.mat";
    state.inspector_expanded_materials.insert(mat_path.into());
    state.inspector_material_assets.insert(
        mat_path.into(),
        unbound_runtime::editor_gui_ubi1::NativeImporterData {
            asset_path: mat_path.into(),
            importer_type: "Material".into(),
            guid: "mat-guid".into(),
            main_asset_instance_id: 300,
            payload: unbound_runtime::editor_gui_ubi1::NativeImporterPayload::Material(
                unbound_runtime::editor_gui_ubi1::MaterialAssetData {
                    shader_name: "Universal Render Pipeline/Lit".into(),
                    render_queue: 2000,
                    raw_render_queue: -1,
                    shader_render_queue: 2000,
                    enable_instancing: true,
                    double_sided_gi: false,
                    properties: vec![unbound_runtime::editor_gui_ubi1::MaterialShaderProp {
                        name: "_BaseColor".into(),
                        display_name: "Base Color".into(),
                        prop_type: 0,
                        value: unbound_runtime::editor_gui_ubi1::MaterialShaderPropValue::Color([
                            0.8, 0.8, 0.8, 1.0,
                        ]),
                        ..Default::default()
                    }],
                    ..Default::default()
                },
            ),
        },
    );
    let _ = run_once(&mut state);
    let mat_expanded_out = run_once(&mut state);
    let mat_expanded_hdrs = collect_header_rects(&mat_expanded_out.shapes, header_fill);
    assert_eq!(mat_expanded_hdrs.len(), 4);
    assert_eq!(
        expanded_hdrs[3], mat_expanded_hdrs[3],
        "Material sub-inspector header jittered on expand: collapsed={:?} vs expanded={:?}",
        expanded_hdrs[3], mat_expanded_hdrs[3]
    );
    let texts = collect_texts(&mat_expanded_out.shapes);
    let select_rect = texts
        .iter()
        .find(|(t, _)| t == "Select")
        .map(|(_, r)| *r)
        .expect("Select button text missing in Material header");
    assert!(
        select_rect.right() <= mat_expanded_hdrs[3].right(),
        "Select button clipped past Material header right edge: {select_rect:?} vs {:?}",
        mat_expanded_hdrs[3]
    );
}

#[test]
fn embedded_and_standalone_material_inspector_hides_raw_yaml_in_normal_mode() {
    let (mut state, bridge) = make_skinned_inspector_state();
    let mat_path = "Assets/Materials/HeroBody.mat";
    state.inspector_expanded_materials.insert(mat_path.into());

    let raw_material_props = vec![
        SerializedProp {
            property_path: "m_Shader".into(),
            name: "m_Shader".into(),
            property_type: "ObjectReference".into(),
            type_name: "PPtr<$Shader>".into(),
            value: json!({ "instanceId": 99, "name": "Universal Render Pipeline/Lit" }),
            ..Default::default()
        },
        SerializedProp {
            property_path: "m_ValidKeywords".into(),
            name: "m_ValidKeywords".into(),
            property_type: "Array".into(),
            type_name: "string[]".into(),
            value: json!(["_NORMALMAP"]),
            ..Default::default()
        },
        SerializedProp {
            property_path: "m_InvalidKeywords".into(),
            name: "m_InvalidKeywords".into(),
            property_type: "Array".into(),
            type_name: "string[]".into(),
            value: json!([]),
            ..Default::default()
        },
        SerializedProp {
            property_path: "m_LightmapFlags".into(),
            name: "m_LightmapFlags".into(),
            property_type: "Integer".into(),
            type_name: "int".into(),
            value: json!(4),
            ..Default::default()
        },
        SerializedProp {
            property_path: "m_StringTagMap".into(),
            name: "m_StringTagMap".into(),
            property_type: "Generic".into(),
            type_name: "map".into(),
            value: json!({}),
            ..Default::default()
        },
        SerializedProp {
            property_path: "m_DisabledShaderPasses".into(),
            name: "m_DisabledShaderPasses".into(),
            property_type: "Array".into(),
            type_name: "string[]".into(),
            value: json!([]),
            ..Default::default()
        },
        SerializedProp {
            property_path: "m_LockedProperties".into(),
            name: "m_LockedProperties".into(),
            property_type: "String".into(),
            type_name: "string".into(),
            value: json!(""),
            ..Default::default()
        },
        SerializedProp {
            property_path: "m_BuildTextureStacks".into(),
            name: "m_BuildTextureStacks".into(),
            property_type: "Array".into(),
            type_name: "array".into(),
            value: json!([]),
            ..Default::default()
        },
        SerializedProp {
            property_path: "m_CustomRenderQueue".into(),
            name: "m_CustomRenderQueue".into(),
            property_type: "Integer".into(),
            type_name: "int".into(),
            value: json!(2000),
            ..Default::default()
        },
        SerializedProp {
            property_path: "m_EnableInstancingVariants".into(),
            name: "m_EnableInstancingVariants".into(),
            property_type: "Boolean".into(),
            type_name: "bool".into(),
            value: json!(true),
            ..Default::default()
        },
        SerializedProp {
            property_path: "m_DoubleSidedGI".into(),
            name: "m_DoubleSidedGI".into(),
            property_type: "Boolean".into(),
            type_name: "bool".into(),
            value: json!(false),
            ..Default::default()
        },
        SerializedProp {
            property_path: "m_SavedProperties".into(),
            name: "m_SavedProperties".into(),
            property_type: "Generic".into(),
            type_name: "UnityPropertySheet".into(),
            value: json!({
                "m_TexEnvs": [{
                    "first": "_BaseMap",
                    "second": {
                        "m_Texture": { "name": "Hero_Albedo" },
                        "m_Scale": { "x": 1.0, "y": 1.0 },
                        "m_Offset": { "x": 0.0, "y": 0.0 }
                    }
                }],
                "m_Floats": [{ "first": "_Smoothness", "second": 0.65 }],
                "m_Colors": [{ "first": "_BaseColor", "second": { "r": 1.0, "g": 0.9, "b": 0.8, "a": 1.0 } }]
            }),
            ..Default::default()
        },
    ];
    state
        .inspector_material_props
        .insert(mat_path.into(), raw_material_props.clone());

    let ctx = egui::Context::default();
    let render_texts = |state: &mut EditorState| -> Vec<String> {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                pos2(0.0, 0.0),
                vec2(380.0, 1400.0),
            )),
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| {
            show(ui, state, &bridge);
        });
        out.textures_delta.clear();
        collect_texts(&out.shapes)
            .into_iter()
            .map(|(t, _)| t)
            .collect()
    };

    // 1. Embedded fallback mode (normal): clean parsed properties, ZERO raw YAML internals
    let texts = render_texts(&mut state);
    for forbidden in [
        "Valid Keywords",
        "Invalid Keywords",
        "Lightmap Flags",
        "String Tag Map",
        "Disabled Shader Passes",
        "Locked Properties",
        "Saved Properties",
        "Build Texture Stacks",
    ] {
        assert!(
            !texts.iter().any(|t| t == forbidden),
            "raw YAML internal `{forbidden}` leaked into embedded Material inspector: {texts:?}"
        );
    }
    for expected in [
        "Shader",
        "Shader Properties",
        "Base Map",
        "Smoothness",
        "Base Color",
        "Advanced Options",
        "Render Queue",
        "Enable GPU Instancing",
        "Double Sided GI",
    ] {
        assert!(
            texts.iter().any(|t| t == expected),
            "expected `{expected}` in embedded Material inspector: {texts:?}"
        );
    }

    // 2. Embedded debug mode: raw YAML internals ARE visible
    state.inspector_debug_mode = true;
    let debug_texts = render_texts(&mut state);
    assert!(
        debug_texts.iter().any(|t| t == "Valid Keywords"),
        "expected raw Debug fields in Debug mode: {debug_texts:?}"
    );

    // 3. Standalone .mat Asset Inspector with UBI1 URP Lit payload (normal mode):
    // Surface Options / Surface Inputs / Advanced Options + zero raw YAML
    state.inspector_debug_mode = false;
    state.selected_ids.clear();
    state.active_selection_id = None;
    state.selected_asset_path = Some(mat_path.into());
    state.inspected_asset_props = raw_material_props;
    state.inspected_importer_draft = Some(unbound_runtime::editor_gui_ubi1::NativeImporterData {
        asset_path: mat_path.into(),
        importer_type: "Material".into(),
        guid: "mat-guid".into(),
        main_asset_instance_id: 300,
        payload: unbound_runtime::editor_gui_ubi1::NativeImporterPayload::Material(
            unbound_runtime::editor_gui_ubi1::MaterialAssetData {
                shader_name: "Universal Render Pipeline/Lit".into(),
                render_queue: 2000,
                raw_render_queue: -1,
                shader_render_queue: 2000,
                enable_instancing: true,
                double_sided_gi: false,
                properties: vec![
                    unbound_runtime::editor_gui_ubi1::MaterialShaderProp {
                        name: "_Surface".into(),
                        display_name: "Surface Type".into(),
                        prop_type: 2,
                        value: unbound_runtime::editor_gui_ubi1::MaterialShaderPropValue::Float(
                            0.0,
                        ),
                        ..Default::default()
                    },
                    unbound_runtime::editor_gui_ubi1::MaterialShaderProp {
                        name: "_BaseMap".into(),
                        display_name: "Base Map".into(),
                        prop_type: 4,
                        value: unbound_runtime::editor_gui_ubi1::MaterialShaderPropValue::Texture {
                            asset_path: "Assets/Textures/Hero_Albedo.png".into(),
                            name: "Hero_Albedo".into(),
                            instance_id: 77,
                            scale: [1.0, 1.0],
                            offset: [0.0, 0.0],
                        },
                        ..Default::default()
                    },
                    unbound_runtime::editor_gui_ubi1::MaterialShaderProp {
                        name: "_Metallic".into(),
                        display_name: "Metallic".into(),
                        prop_type: 3,
                        range_min: 0.0,
                        range_max: 1.0,
                        value: unbound_runtime::editor_gui_ubi1::MaterialShaderPropValue::Range(
                            0.25,
                        ),
                        ..Default::default()
                    },
                ],
                ..Default::default()
            },
        ),
    });
    let standalone_texts = render_texts(&mut state);
    for expected in [
        "Shader",
        "Surface Options",
        "Surface Type",
        "Opaque",
        "Surface Inputs",
        "Base Map",
        "Metallic",
        "Advanced Options",
        "Render Queue",
        "Enable GPU Instancing",
        "Double Sided GI",
    ] {
        assert!(
            standalone_texts.iter().any(|t| t == expected),
            "expected `{expected}` in standalone Material inspector: {standalone_texts:?}"
        );
    }
    for forbidden in ["Valid Keywords", "Saved Properties", "Build Texture Stacks"] {
        assert!(
            !standalone_texts.iter().any(|t| t == forbidden),
            "raw YAML `{forbidden}` leaked into standalone Material inspector"
        );
    }
}

#[test]
fn material_serialized_fallback_commits_unity_array_data_paths() {
    let (mut state, bridge) = make_skinned_inspector_state();
    let mat_path = "Assets/Materials/HeroBody.mat";
    state.selected_ids.clear();
    state.active_selection_id = None;
    state.selected_asset_path = Some(mat_path.into());
    state.inspected_importer_draft = None;
    state.inspected_asset_props = vec![SerializedProp {
        property_path: "m_SavedProperties".into(),
        name: "m_SavedProperties".into(),
        property_type: "Generic".into(),
        type_name: "UnityPropertySheet".into(),
        value: json!({
            "m_Floats": [
                { "first": "_Smoothness", "second": 0.5 }
            ],
            "m_Ints": [
                { "first": "_StencilRef", "second": 2 }
            ]
        }),
        ..Default::default()
    }];

    let ctx = egui::Context::default();
    let run_with_events = |state: &mut EditorState, events: Vec<egui::Event>| -> egui::FullOutput {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::pos2(0.0, 0.0),
                egui::vec2(360.0, 900.0),
            )),
            events,
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| {
            super::show(ui, state, &bridge);
        });
        out.textures_delta.clear();
        out
    };

    let _ = run_with_events(&mut state, vec![]);
    let out = run_with_events(&mut state, vec![]);
    let texts = collect_texts(&out.shapes);
    assert!(texts.iter().any(|(t, _)| t == "Smoothness"));
    assert!(texts.iter().any(|(t, _)| t == "Stencil Ref"));

    // Drag the float field (`0.5`) and verify the committed path uses `.Array.data[0].second`
    let float_rect = texts
        .iter()
        .find(|(t, _)| t == "0.5")
        .map(|(_, r)| *r)
        .expect("Smoothness float drag value not found");
    let start = float_rect.center();
    let end = egui::pos2(start.x + 25.0, start.y);
    let _ = run_with_events(
        &mut state,
        vec![
            egui::Event::PointerMoved(start),
            egui::Event::PointerButton {
                pos: start,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ],
    );
    let _ = run_with_events(&mut state, vec![egui::Event::PointerMoved(end)]);
    let _ = run_with_events(
        &mut state,
        vec![egui::Event::PointerButton {
            pos: end,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }],
    );

    let mut committed_paths = Vec::new();
    while let Some(cmd) = bridge.pop_native_command() {
        if let crate::bridge::NativeGuiCommand::AssetPropertySet { property_path, .. } = cmd.command
        {
            committed_paths.push(property_path);
        }
    }
    assert!(
        committed_paths
            .iter()
            .any(|p| p == "m_SavedProperties.m_Floats.Array.data[0].second"),
        "expected Unity Array.data[0].second path for m_Floats, got: {committed_paths:?}"
    );

    // Drag the int field (`2`) and verify m_Ints also commits `.Array.data[0].second`
    let int_rect = texts
        .iter()
        .find(|(t, _)| t == "2")
        .map(|(_, r)| *r)
        .expect("Stencil Ref int drag value not found");
    let istart = int_rect.center();
    let iend = egui::pos2(istart.x + 25.0, istart.y);
    let _ = run_with_events(
        &mut state,
        vec![
            egui::Event::PointerMoved(istart),
            egui::Event::PointerButton {
                pos: istart,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ],
    );
    let _ = run_with_events(&mut state, vec![egui::Event::PointerMoved(iend)]);
    let _ = run_with_events(
        &mut state,
        vec![egui::Event::PointerButton {
            pos: iend,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }],
    );

    let mut int_paths = Vec::new();
    while let Some(cmd) = bridge.pop_native_command() {
        if let crate::bridge::NativeGuiCommand::AssetPropertySet { property_path, .. } = cmd.command
        {
            int_paths.push(property_path);
        }
    }
    assert!(
        int_paths
            .iter()
            .any(|p| p == "m_SavedProperties.m_Ints.Array.data[0].second"),
        "expected Unity Array.data[0].second path for m_Ints, got: {int_paths:?}"
    );
}

#[test]
fn embedded_material_drag_coalesces_to_single_importer_apply_on_release() {
    let (mut state, bridge) = make_skinned_inspector_state();
    let mat_path = "Assets/Materials/HeroBody.mat";
    // Collapse SkinnedMeshRenderer so the embedded Material card is near the top of the viewport.
    state.inspector_collapsed_comps.insert("comp:1:100".into());
    state.inspector_collapsed_comps.insert("comp:1:101".into());
    state.inspector_collapsed_comps.insert("comp:1:102".into());
    state.inspector_expanded_materials.insert(mat_path.into());
    state.inspector_material_assets.insert(
        mat_path.into(),
        unbound_runtime::editor_gui_ubi1::NativeImporterData {
            asset_path: mat_path.into(),
            importer_type: "Material".into(),
            guid: "mat-guid".into(),
            main_asset_instance_id: 300,
            payload: unbound_runtime::editor_gui_ubi1::NativeImporterPayload::Material(
                unbound_runtime::editor_gui_ubi1::MaterialAssetData {
                    shader_name: "Universal Render Pipeline/Lit".into(),
                    render_queue: 2000,
                    raw_render_queue: -1,
                    shader_render_queue: 2000,
                    enable_instancing: true,
                    double_sided_gi: false,
                    properties: vec![unbound_runtime::editor_gui_ubi1::MaterialShaderProp {
                        name: "_Metallic".into(),
                        display_name: "Metallic".into(),
                        prop_type: 3,
                        range_min: 0.0,
                        range_max: 1.0,
                        value: unbound_runtime::editor_gui_ubi1::MaterialShaderPropValue::Range(
                            0.25,
                        ),
                        ..Default::default()
                    }],
                    ..Default::default()
                },
            ),
        },
    );

    let ctx = egui::Context::default();
    let run_with_events = |state: &mut EditorState, events: Vec<egui::Event>| -> egui::FullOutput {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::pos2(0.0, 0.0),
                egui::vec2(360.0, 900.0),
            )),
            events,
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| {
            super::show(ui, state, &bridge);
        });
        out.textures_delta.clear();
        out
    };

    let _ = run_with_events(&mut state, vec![]);
    let out = run_with_events(&mut state, vec![]);
    let texts = collect_texts(&out.shapes);
    // The Metallic slider's DragValue shows "0.25"
    let val_rect = texts
        .iter()
        .find(|(t, _)| t == "0.25")
        .map(|(_, r)| *r)
        .expect("Metallic value box not found");
    let start = val_rect.center();

    // Frame 1: pointer down
    let _ = run_with_events(
        &mut state,
        vec![
            egui::Event::PointerMoved(start),
            egui::Event::PointerButton {
                pos: start,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ],
    );
    // Frame 2 & 3: multi-frame drag while pointer held -> MUST emit 0 ImporterApply commands!
    for dx in [15.0, 30.0] {
        let _ = run_with_events(
            &mut state,
            vec![egui::Event::PointerMoved(egui::pos2(start.x + dx, start.y))],
        );
        assert!(
            bridge.pop_native_command().is_none(),
            "embedded Material emitted ImporterApply mid-drag at dx={dx}"
        );
    }
    assert!(state.inspector_material_dirty.contains(mat_path));

    // Frame 4: release pointer -> MUST commit exactly ONE ImporterApply!
    let _ = run_with_events(
        &mut state,
        vec![egui::Event::PointerButton {
            pos: egui::pos2(start.x + 30.0, start.y),
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }],
    );
    let _ = run_with_events(&mut state, vec![]);
    let mut apply_count = 0usize;
    while let Some(cmd) = bridge.pop_native_command() {
        if matches!(
            cmd.command,
            crate::bridge::NativeGuiCommand::ImporterApply { .. }
        ) {
            apply_count += 1;
        }
    }
    assert_eq!(
        apply_count, 1,
        "expected exactly 1 ImporterApply after multi-frame embedded Material drag"
    );
    assert!(!state.inspector_material_dirty.contains(mat_path));
}
