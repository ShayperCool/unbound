use super::{
    PropTarget, commit_coalesced_edit, draw_serialized_prop, finish_live_drag_if_pointer_up,
    flags_enum_summary, reorder_target_index,
    values::{
        json_to_ivec2, json_to_ivec3, json_to_rgba, json_to_vec2, json_to_vec3, json_to_vec4,
    },
};
use crate::{
    bridge::{EditorBridge, NativeGuiCommand, RefreshFlags},
    state::{LiveDragUndoState, SerializedProp},
    widgets::DragChange,
};
use serde_json::json;
use std::sync::Arc;
use unbound_mcp::SharedState;

#[test]
fn live_drag_coalesces_into_single_undo_group_and_commits_on_release() {
    let bridge = EditorBridge::new(Arc::new(SharedState::new()));
    let mut drag_state: Option<LiveDragUndoState> = None;

    let make_pos = |x: f32| NativeGuiCommand::TransformSet {
        id: "go1".into(),
        space: "local".into(),
        position: None,
        local_position: Some([x, 0.0, 0.0]),
        euler_angles: None,
        local_euler_angles: None,
        local_scale: None,
        undo_group_name: None,
    };
    let refresh = RefreshFlags::new(false, true, false);

    // Control 1: pressing and releasing without changing value emits zero requests.
    commit_coalesced_edit(
        &mut drag_state,
        &bridge,
        "tf::pos::go1",
        "Move Transform",
        make_pos(0.0),
        DragChange {
            changed: false,
            dragging: true,
            stopped: false,
        },
        refresh,
    );
    commit_coalesced_edit(
        &mut drag_state,
        &bridge,
        "tf::pos::go1",
        "Move Transform",
        make_pos(0.0),
        DragChange {
            changed: false,
            dragging: false,
            stopped: true,
        },
        refresh,
    );
    assert!(bridge.pop_native_command().is_none());
    assert!(drag_state.is_none());

    // 10 rapid drag frames -> 1 undo_begin_group + coalesced preview (no hierarchy/inspector spam).
    for step in 1..=10 {
        commit_coalesced_edit(
            &mut drag_state,
            &bridge,
            "tf::pos::go1",
            "Move Transform",
            make_pos(step as f32),
            DragChange {
                changed: true,
                dragging: true,
                stopped: false,
            },
            refresh,
        );
    }
    assert!(drag_state.as_ref().is_some_and(|d| d.undo_group_open));

    // Release on final value (even with changed=false on release frame) commits final value + 1 undo_end_group.
    commit_coalesced_edit(
        &mut drag_state,
        &bridge,
        "tf::pos::go1",
        "Move Transform",
        make_pos(10.0),
        DragChange {
            changed: false,
            dragging: false,
            stopped: true,
        },
        refresh,
    );
    assert!(drag_state.is_none());

    let mut drained = Vec::new();
    while let Some(cmd) = bridge.pop_native_command() {
        drained.push(cmd);
    }
    let kinds: Vec<&str> = drained.iter().map(|c| c.command.kind_key()).collect();
    assert_eq!(
        kinds,
        vec!["undo_begin_group", "transform_set", "undo_end_group"]
    );
    assert!(matches!(
        &drained[0].command,
        NativeGuiCommand::UndoBeginGroup { name } if name == "Move Transform"
    ));
    assert!(matches!(
        &drained[1].command,
        NativeGuiCommand::TransformSet {
            local_position: Some([x, 0.0, 0.0]),
            ..
        } if (*x - 10.0).abs() < 1e-4
    ));
    assert_eq!(drained[1].refresh, refresh);
    assert!(matches!(
        &drained[2].command,
        NativeGuiCommand::UndoEndGroup { collapse: true }
    ));

    // Control 2: discrete edit (typing + Enter) commits immediately without undo_begin_group.
    commit_coalesced_edit(
        &mut drag_state,
        &bridge,
        "tf::pos::go1",
        "Move Transform",
        make_pos(25.0),
        DragChange {
            changed: true,
            dragging: false,
            stopped: false,
        },
        refresh,
    );
    let discrete = bridge.pop_native_command().expect("discrete commit");
    assert!(matches!(
        discrete.command,
        NativeGuiCommand::TransformSet {
            local_position: Some([x, 0.0, 0.0]),
            ..
        } if (x - 25.0).abs() < 1e-4
    ));
    assert!(bridge.pop_native_command().is_none());

    // Control 3: abandoned drag closes open undo group when pointer is released elsewhere.
    commit_coalesced_edit(
        &mut drag_state,
        &bridge,
        "tf::rot::go1",
        "Rotate Transform",
        NativeGuiCommand::TransformSet {
            id: "go1".into(),
            space: "local".into(),
            position: None,
            local_position: None,
            euler_angles: None,
            local_euler_angles: Some([0.0, 30.0, 0.0]),
            local_scale: None,
            undo_group_name: None,
        },
        DragChange {
            changed: true,
            dragging: true,
            stopped: false,
        },
        refresh,
    );
    finish_live_drag_if_pointer_up(&mut drag_state, false, &bridge);
    assert!(drag_state.is_none());
    let mut after_abandon = Vec::new();
    while let Some(cmd) = bridge.pop_native_command() {
        after_abandon.push(cmd.command.kind_key());
    }
    assert_eq!(
        after_abandon,
        vec!["undo_begin_group", "transform_set", "undo_end_group"]
    );

    // Control 4: Asset property live drags skip disk saves during drag (save=false)
    // and write to disk (save=true) on release and on abandoned pointer-up.
    let asset_target = PropTarget::Asset {
        asset_path: "Assets/Config.asset",
    };
    asset_target.commit_coalesced(
        &mut drag_state,
        &bridge,
        "m_Speed",
        json!(2.0),
        "Edit m_Speed",
        DragChange {
            changed: true,
            dragging: true,
            stopped: false,
        },
    );
    let begin_req = bridge.pop_native_command().expect("asset drag begin");
    assert_eq!(begin_req.command.kind_key(), "undo_begin_group");
    let preview_req = bridge.pop_native_command().expect("asset drag preview");
    assert!(matches!(
        preview_req.command,
        NativeGuiCommand::AssetPropertySet { save: false, .. }
    ));

    asset_target.commit_coalesced(
        &mut drag_state,
        &bridge,
        "m_Speed",
        json!(5.0),
        "Edit m_Speed",
        DragChange {
            changed: false,
            dragging: false,
            stopped: true,
        },
    );
    let commit_req = bridge
        .pop_native_command()
        .expect("asset drag release commit");
    assert!(matches!(
        &commit_req.command,
        NativeGuiCommand::AssetPropertySet { value, save: true, .. } if value == &json!(5.0)
    ));
    let end_req = bridge.pop_native_command().expect("asset drag end");
    assert_eq!(end_req.command.kind_key(), "undo_end_group");

    // Abandoned asset drag must still flush save=true before undo_end_group.
    asset_target.commit_coalesced(
        &mut drag_state,
        &bridge,
        "m_Speed",
        json!(7.5),
        "Edit m_Speed",
        DragChange {
            changed: true,
            dragging: true,
            stopped: false,
        },
    );
    while bridge.pop_native_command().is_some() {}
    finish_live_drag_if_pointer_up(&mut drag_state, false, &bridge);
    let flush_req = bridge
        .pop_native_command()
        .expect("abandoned asset save commit");
    assert!(matches!(
        &flush_req.command,
        NativeGuiCommand::AssetPropertySet { value, save: true, .. } if value == &json!(7.5)
    ));
    let abandon_end = bridge.pop_native_command().expect("abandoned asset end");
    assert_eq!(abandon_end.command.kind_key(), "undo_end_group");
}

#[test]
fn compound_value_parsers_handle_arrays_and_objects() {
    assert_eq!(json_to_vec2(&json!([1.5, -2.25])), [1.5, -2.25]);
    assert_eq!(json_to_vec2(&json!({"x": 3.0, "y": 4.0})), [3.0, 4.0]);

    assert_eq!(json_to_ivec2(&json!([7, -9])), [7, -9]);
    assert_eq!(json_to_ivec2(&json!({"x": 1, "y": 2})), [1, 2]);

    assert_eq!(json_to_vec3(&json!([1.0, 2.0, 3.0])), [1.0, 2.0, 3.0]);
    assert_eq!(
        json_to_vec3(&json!({"x": -1.0, "y": 0.5, "z": 2.5})),
        [-1.0, 0.5, 2.5]
    );

    assert_eq!(json_to_ivec3(&json!([4, 5, 6])), [4, 5, 6]);
    assert_eq!(json_to_ivec3(&json!({"x": -1, "y": 0, "z": 2})), [-1, 0, 2]);

    assert_eq!(
        json_to_vec4(&json!([0.1, 0.2, 0.3, 0.4])),
        [0.1, 0.2, 0.3, 0.4]
    );
    assert_eq!(
        json_to_rgba(&json!([0.2, 0.4, 0.6, 0.8])),
        [0.2, 0.4, 0.6, 0.8]
    );
    assert_eq!(
        json_to_rgba(&json!({"r": 0.1, "g": 0.3, "b": 0.5, "a": 0.7})),
        [0.1, 0.3, 0.5, 0.7]
    );
}

#[test]
fn reorder_target_index_handles_downward_and_upward_drags_without_off_by_one() {
    // List of 4 items [A, B, C, D]:
    // Dragging A (0) to slot 0 or slot 1 (above B) is a no-op -> target 0.
    assert_eq!(reorder_target_index(0, 0, 4), 0);
    assert_eq!(reorder_target_index(0, 1, 4), 0);
    // Dragging A (0) above C (slot 2) -> lands at index 1 (between B and C).
    assert_eq!(reorder_target_index(0, 2, 4), 1);
    // Dragging A (0) below D (slot 4) -> lands at index 3 (end).
    assert_eq!(reorder_target_index(0, 4, 4), 3);
    // Dragging D (3) above B (slot 1) -> lands at index 1.
    assert_eq!(reorder_target_index(3, 1, 4), 1);
    // Dragging D (3) to slot 3 or 4 -> no-op (index 3).
    assert_eq!(reorder_target_index(3, 3, 4), 3);
    assert_eq!(reorder_target_index(3, 4, 4), 3);
}

#[test]
fn flags_enum_summary_handles_explicit_everything_minus_one() {
    let names: Vec<String> = ["Everything", "Nothing", "Alpha", "Beta", "Gamma"]
        .into_iter()
        .map(String::from)
        .collect();
    let values = [-1i64, 0, 1, 2, 4];

    assert_eq!(flags_enum_summary(0, &names, &values), "Nothing");
    assert_eq!(flags_enum_summary(-1, &names, &values), "Everything");
    // All individual positive bits set (1 | 2 | 4 = 7) must also report "Everything"
    // even when Everything = -1 is in the enum value list.
    assert_eq!(flags_enum_summary(7, &names, &values), "Everything");
    assert_eq!(flags_enum_summary(1, &names, &values), "Alpha");
    assert_eq!(flags_enum_summary(3, &names, &values), "Mixed...");
}

#[test]
fn mixed_textarea_blur_without_edit_does_not_wipe_values() {
    let ctx = egui::Context::default();
    let theme = crate::theme::Theme::from_preset(crate::theme::ThemePreset::Noir);
    let bridge = EditorBridge::new(std::sync::Arc::default());
    let mut prop = SerializedProp {
        name: "bio".into(),
        property_path: "bio".into(),
        property_type: "String".into(),
        value: json!("Original"),
        has_multiple_different_values: true,
        text_area: Some((2, 6)),
        ..Default::default()
    };
    let mut picker = None;
    let mut live_drag = None;
    let target = PropTarget::Component {
        go_id: "go:1",
        comp_id: "comp:1",
        comp_type: "TestScript",
        extra_comp_ids: &[],
        is_prefab_instance: false,
    };

    // Frame 1: render mixed TextArea and focus it by clicking inside it.
    let mut text_rect = egui::Rect::NOTHING;
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
        ui.set_width(300.0);
        draw_serialized_prop(
            ui,
            &theme,
            &mut prop,
            target,
            None,
            &[],
            &mut picker,
            &mut live_drag,
            &bridge,
        );
        text_rect = ui.min_rect();
    });
    out.textures_delta.clear();

    let click_pos = text_rect.center();
    let mut click_in = egui::RawInput::default();
    click_in.events.push(egui::Event::PointerButton {
        pos: click_pos,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    click_in.events.push(egui::Event::PointerButton {
        pos: click_pos,
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    });
    let mut out = ctx.run_ui(click_in, |ui| {
        ui.set_width(300.0);
        draw_serialized_prop(
            ui,
            &theme,
            &mut prop,
            target,
            None,
            &[],
            &mut picker,
            &mut live_drag,
            &bridge,
        );
    });
    out.textures_delta.clear();

    // Frame 3: blur by clicking outside without typing anything.
    let outside = egui::pos2(text_rect.right() + 100.0, text_rect.bottom() + 100.0);
    let mut blur_in = egui::RawInput::default();
    blur_in.events.push(egui::Event::PointerButton {
        pos: outside,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    blur_in.events.push(egui::Event::PointerButton {
        pos: outside,
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    });
    let mut out = ctx.run_ui(blur_in, |ui| {
        ui.set_width(300.0);
        draw_serialized_prop(
            ui,
            &theme,
            &mut prop,
            target,
            None,
            &[],
            &mut picker,
            &mut live_drag,
            &bridge,
        );
    });
    out.textures_delta.clear();

    assert!(
        bridge.pop_native_command().is_none(),
        "blurring a mixed [TextArea] without editing must not emit a wipe command"
    );
}

#[test]
fn read_only_boolean_prop_ignores_clicks() {
    let ctx = egui::Context::default();
    let theme = crate::theme::Theme::from_preset(crate::theme::ThemePreset::Noir);
    let bridge = EditorBridge::new(std::sync::Arc::default());
    let mut prop = SerializedProp {
        name: "lockedFlag".into(),
        property_path: "lockedFlag".into(),
        property_type: "Boolean".into(),
        value: json!(false),
        is_read_only: true,
        ..Default::default()
    };
    let mut picker = None;
    let mut live_drag = None;
    let target = PropTarget::Component {
        go_id: "go:1",
        comp_id: "comp:1",
        comp_type: "TestScript",
        extra_comp_ids: &[],
        is_prefab_instance: false,
    };

    let mut row_rect = egui::Rect::NOTHING;
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
        ui.set_width(300.0);
        draw_serialized_prop(
            ui,
            &theme,
            &mut prop,
            target,
            None,
            &[],
            &mut picker,
            &mut live_drag,
            &bridge,
        );
        row_rect = ui.min_rect();
    });
    out.textures_delta.clear();

    let click_pos = egui::pos2(row_rect.center().x + 20.0, row_rect.center().y);
    let mut click = egui::RawInput::default();
    click.events.push(egui::Event::PointerButton {
        pos: click_pos,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    click.events.push(egui::Event::PointerButton {
        pos: click_pos,
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    });
    let mut out = ctx.run_ui(click, |ui| {
        ui.set_width(300.0);
        draw_serialized_prop(
            ui,
            &theme,
            &mut prop,
            target,
            None,
            &[],
            &mut picker,
            &mut live_drag,
            &bridge,
        );
    });
    out.textures_delta.clear();

    assert_eq!(prop.value, json!(false));
    assert!(bridge.pop_native_command().is_none());
}
