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
