use super::*;
use crate::{
    bridge::{EditorBridge, NativeGuiCommand},
    panels::asset_inspectors::show_specialized_asset_inspector,
    state::EditorState,
    theme::ThemePreset,
};
use egui::{Pos2, Rect, Vec2};
use serde_json::json;
use std::sync::Arc;
use unbound_mcp::SharedState;
use unbound_runtime::editor_gui_ubi1::{
    NativeImporterData, NativeImporterPayload, TextureImporterData,
};

fn run_test_ui(
    ctx: &egui::Context,
    input: egui::RawInput,
    add_contents: impl FnMut(&mut egui::Ui),
) -> egui::FullOutput {
    let mut out = ctx.run_ui(input, add_contents);
    out.textures_delta.clear();
    out
}

#[test]
fn renders_canvas_toolbar_split_and_search_primitives_without_panicking() {
    let ctx = egui::Context::default();
    let theme = Theme::from_preset(ThemePreset::Noir);
    let mut foldouts = HashMap::new();
    let mut textures = HashMap::new();
    textures.insert((7u64, 6u8, 0u8), egui::TextureId::Managed(0));

    let cmds = vec![
        GuiCmd {
            id: "tb".into(),
            kind: "toolbar".into(),
            value: json!(0),
            options: vec!["EditMode".into(), "PlayMode".into()],
            enabled: true,
            ..Default::default()
        },
        GuiCmd {
            id: "sf".into(),
            kind: "search_field".into(),
            label: "Search...".into(),
            value: json!(""),
            enabled: true,
            ..Default::default()
        },
        GuiCmd {
            id: "cv".into(),
            kind: "canvas_begin".into(),
            rect: Some([0.0, 0.0, 320.0, 200.0]),
            enabled: true,
            ..Default::default()
        },
        GuiCmd {
            id: "c0".into(),
            kind: "clip_begin".into(),
            rect: Some([0.0, 0.0, 320.0, 200.0]),
            enabled: true,
            ..Default::default()
        },
        GuiCmd {
            id: "t0".into(),
            kind: "texture".into(),
            rect: Some([16.0, 16.0, 128.0, 128.0]),
            texture: Some(GuiTextureRef {
                handle: 7,
                width: 128,
                height: 128,
                uv: [0.0, 0.0, 1.0, 1.0],
                tint: [1.0, 1.0, 1.0, 1.0],
                channel_mask: 6,
                mip_level: 0,
            }),
            enabled: true,
            ..Default::default()
        },
        GuiCmd {
            id: "r0".into(),
            kind: "rect_fill".into(),
            rect: Some([16.0, 16.0, 64.0, 64.0]),
            color: Some([0.0, 0.5, 0.2, 0.2]),
            stroke_color: Some([0.0, 1.0, 0.4, 1.0]),
            thickness: 1.5,
            enabled: true,
            ..Default::default()
        },
        GuiCmd {
            id: "l0".into(),
            kind: "lines".into(),
            color: Some([1.0, 1.0, 1.0, 0.8]),
            thickness: 1.0,
            points: vec![[0.0, 0.0], [100.0, 100.0]],
            enabled: true,
            ..Default::default()
        },
        GuiCmd {
            id: "c1".into(),
            kind: "clip_end".into(),
            enabled: true,
            ..Default::default()
        },
        GuiCmd {
            id: "cv_end".into(),
            kind: "canvas_end".into(),
            enabled: true,
            ..Default::default()
        },
    ];

    let mut events = Vec::new();
    let _ = run_test_ui(&ctx, egui::RawInput::default(), |ui| {
        ui.set_width(640.0);
        events =
            render_gui_stream_with_textures(ui, &theme, "win:1", &cmds, &mut foldouts, &textures);
    });
    assert!(events.is_empty());
}

#[test]
fn clicking_open_sprite_editor_in_texture_importer_sends_native_command() {
    let ctx = egui::Context::default();
    let bridge = EditorBridge::new(Arc::new(SharedState::new()));
    let theme = Theme::from_preset(ThemePreset::Noir);
    let mut state = EditorState::new(ThemePreset::Noir);
    let tex = TextureImporterData {
        texture_type: 8, // Sprite (2D and UI)
        ..Default::default()
    };
    let importer = NativeImporterData {
        asset_path: "Assets/Sprites/HeroSheet.png".into(),
        importer_type: "UnityEditor.TextureImporter".into(),
        guid: "g1".into(),
        main_asset_instance_id: 101,
        payload: NativeImporterPayload::Texture(tex),
    };
    state.inspected_importer_clean = Some(importer.clone());
    state.inspected_importer_draft = Some(importer);

    // Warm layout and locate "Open Sprite Editor" button center.
    let mut btn_center = None;
    for _ in 0..2 {
        let out = run_test_ui(&ctx, egui::RawInput::default(), |ui| {
            ui.set_width(420.0);
            assert!(show_specialized_asset_inspector(
                ui,
                &mut state,
                &bridge,
                &theme,
                "Assets/Sprites/HeroSheet.png",
            ));
        });
        for clipped in &out.shapes {
            if let egui::Shape::Text(t) = &clipped.shape
                && t.galley.text().contains("Open Sprite Editor")
            {
                btn_center = Some(t.pos + egui::vec2(20.0, 6.0));
                break;
            }
        }
    }
    let pos =
        btn_center.expect("Open Sprite Editor button should be visible for Sprite TextureImporter");
    let mut down = egui::RawInput::default();
    down.events.push(egui::Event::PointerMoved(pos));
    down.events.push(egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    let _ = run_test_ui(&ctx, down, |ui| {
        ui.set_width(420.0);
        show_specialized_asset_inspector(
            ui,
            &mut state,
            &bridge,
            &theme,
            "Assets/Sprites/HeroSheet.png",
        );
    });
    let mut up = egui::RawInput::default();
    up.events.push(egui::Event::PointerMoved(pos));
    up.events.push(egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    });
    let _ = run_test_ui(&ctx, up, |ui| {
        ui.set_width(420.0);
        show_specialized_asset_inspector(
            ui,
            &mut state,
            &bridge,
            &theme,
            "Assets/Sprites/HeroSheet.png",
        );
    });

    let mut queued = Vec::new();
    while let Some(cmd) = bridge.pop_native_command() {
        queued.push(cmd);
    }
    assert!(
        queued.iter().any(|q| matches!(
            &q.command,
            NativeGuiCommand::OpenSpriteEditor { asset_path } if asset_path == "Assets/Sprites/HeroSheet.png"
        )),
        "expected NativeGuiCommand::OpenSpriteEditor for HeroSheet.png, got {queued:?}"
    );
}

#[test]
fn renders_uitk_root_canvas_with_painter2d_mesh_positioned_controls_and_events() {
    let ctx = egui::Context::default();
    let theme = Theme::from_preset(ThemePreset::Noir);
    let mut foldouts = HashMap::new();
    let textures = HashMap::new();

    let cmds = vec![
        GuiCmd {
            id: "__uitk_root__".into(),
            kind: "canvas_begin".into(),
            rect: Some([0.0, 0.0, 640.0, 420.0]),
            color: Some([0.12, 0.13, 0.15, 1.0]),
            value: Value::Bool(true),
            enabled: true,
            ..Default::default()
        },
        GuiCmd {
            id: "box0".into(),
            kind: "rect_fill".into(),
            rect: Some([12.0, 12.0, 200.0, 60.0]),
            color: Some([0.2, 0.22, 0.26, 1.0]),
            corner_radii: [6.0, 6.0, 6.0, 6.0],
            border_widths: Some([1.0, 1.0, 2.0, 1.0]),
            border_colors: Some([
                [0.3, 0.3, 0.3, 1.0],
                [0.3, 0.3, 0.3, 1.0],
                [0.2, 0.6, 0.9, 1.0],
                [0.3, 0.3, 0.3, 1.0],
            ]),
            enabled: true,
            ..Default::default()
        },
        GuiCmd {
            id: "m0".into(),
            kind: "mesh".into(),
            enabled: true,
            mesh: Some(GuiMesh {
                positions: vec![[240.0, 40.0], [340.0, 40.0], [290.0, 120.0]],
                colors: vec![
                    [80, 200, 255, 255],
                    [80, 200, 255, 255],
                    [240, 120, 180, 255],
                ],
                // Include an out-of-bounds triangle to ensure bounds checking never panics.
                indices: vec![0, 1, 2, 0, 1, 99],
            }),
            ..Default::default()
        },
        GuiCmd {
            id: "btn0".into(),
            kind: "button".into(),
            text: "Compile".into(),
            rect: Some([20.0, 90.0, 100.0, 26.0]),
            corner_radii: [4.0, 4.0, 4.0, 4.0],
            enabled: true,
            ..Default::default()
        },
        GuiCmd {
            id: "fld0".into(),
            kind: "foldout".into(),
            label: "Shader Params".into(),
            rect: Some([20.0, 124.0, 180.0, 22.0]),
            value: Value::Bool(true),
            enabled: true,
            ..Default::default()
        },
        GuiCmd {
            id: "sld0".into(),
            kind: "slider".into(),
            label: "Roughness".into(),
            rect: Some([20.0, 152.0, 220.0, 22.0]),
            value: json!(0.5),
            min: Some(0.0),
            max: Some(1.0),
            enabled: true,
            ..Default::default()
        },
        GuiCmd {
            id: "crv0".into(),
            kind: "curve".into(),
            label: "Falloff".into(),
            rect: Some([20.0, 180.0, 220.0, 22.0]),
            points: vec![[0.0, 0.0], [0.5, 0.8], [1.0, 1.0]],
            enabled: true,
            ..Default::default()
        },
        GuiCmd {
            id: "grd0".into(),
            kind: "gradient".into(),
            label: "Ramp".into(),
            rect: Some([20.0, 208.0, 220.0, 22.0]),
            value: json!([
                { "t": 0.0, "r": 0.1, "g": 0.2, "b": 0.4, "a": 1.0 },
                { "t": 1.0, "r": 0.9, "g": 0.95, "b": 1.0, "a": 1.0 }
            ]),
            enabled: true,
            ..Default::default()
        },
        GuiCmd {
            id: "prg0".into(),
            kind: "progress_bar".into(),
            text: "75%".into(),
            rect: Some([20.0, 236.0, 220.0, 20.0]),
            value: json!(0.75),
            enabled: true,
            ..Default::default()
        },
        GuiCmd {
            id: "im0".into(),
            kind: "imgui_substream_begin".into(),
            rect: Some([20.0, 264.0, 220.0, 50.0]),
            enabled: true,
            ..Default::default()
        },
        GuiCmd {
            id: "im_lbl".into(),
            kind: "label".into(),
            text: "Nested IMGUI".into(),
            enabled: true,
            ..Default::default()
        },
        GuiCmd {
            id: "im1".into(),
            kind: "imgui_substream_end".into(),
            enabled: true,
            ..Default::default()
        },
        GuiCmd {
            id: "__uitk_root_end__".into(),
            kind: "canvas_end".into(),
            enabled: true,
            ..Default::default()
        },
    ];

    // 1. Idle pass produces ZERO events (no idle round-trip churn) and emits mesh triangles.
    let mut events = Vec::new();
    let out = run_test_ui(&ctx, egui::RawInput::default(), |ui| {
        ui.set_width(640.0);
        ui.set_height(420.0);
        events = render_gui_stream_with_textures(
            ui,
            &theme,
            "win:uitk:1",
            &cmds,
            &mut foldouts,
            &textures,
        );
    });
    assert!(
        events.is_empty(),
        "idle UITK frame must emit 0 events, got {events:?}"
    );
    assert!(
        out.shapes
            .iter()
            .any(|s| matches!(&s.shape, egui::Shape::Mesh(m) if m.indices.len() == 3)),
        "expected Painter2D triangle mesh shape in egui output"
    );

    // 2. Clicking the empty graph canvas dispatches pointer_down / pointer_up to __uitk__.
    let click_pos = Pos2::new(400.0, 200.0);
    let mut down_input = egui::RawInput::default();
    down_input.events.push(egui::Event::PointerMoved(click_pos));
    down_input.events.push(egui::Event::PointerButton {
        pos: click_pos,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    let _ = run_test_ui(&ctx, down_input, |ui| {
        ui.set_width(640.0);
        ui.set_height(420.0);
        events = render_gui_stream_with_textures(
            ui,
            &theme,
            "win:uitk:1",
            &cmds,
            &mut foldouts,
            &textures,
        );
    });
    assert!(
        events
            .iter()
            .any(|e| e.control_id == "__uitk__" && e.kind == "pointer_down"),
        "expected __uitk__ pointer_down event, got {events:?}"
    );

    // 3. After clicking the empty canvas it holds focus and forwards key_down to __uitk__.
    let mut key_input = egui::RawInput::default();
    key_input.events.push(egui::Event::Key {
        key: egui::Key::Space,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    });
    let _ = run_test_ui(&ctx, key_input, |ui| {
        ui.set_width(640.0);
        ui.set_height(420.0);
        events = render_gui_stream_with_textures(
            ui,
            &theme,
            "win:uitk:1",
            &cmds,
            &mut foldouts,
            &textures,
        );
    });
    assert!(
        events
            .iter()
            .any(|e| e.control_id == "__uitk__" && e.kind == "key_down"),
        "focused UITK canvas must forward key_down, got {events:?}"
    );

    // 4. Scrolling the mouse wheel while hovering over a positioned slider still forwards wheel to __uitk__.
    let slider_pos = Pos2::new(120.0, 162.0);
    let mut wheel_input = egui::RawInput::default();
    wheel_input
        .events
        .push(egui::Event::PointerMoved(slider_pos));
    wheel_input.events.push(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Line,
        delta: Vec2::new(0.0, -3.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers: egui::Modifiers::NONE,
    });
    let _ = run_test_ui(&ctx, wheel_input, |ui| {
        ui.set_width(640.0);
        ui.set_height(420.0);
        events = render_gui_stream_with_textures(
            ui,
            &theme,
            "win:uitk:1",
            &cmds,
            &mut foldouts,
            &textures,
        );
    });
    assert!(
        events
            .iter()
            .any(|e| e.control_id == "__uitk__" && e.kind == "wheel"),
        "wheel over positioned child control must still forward to __uitk__, got {events:?}"
    );
}

#[test]
fn uitk_canvas_handles_non_finite_and_extreme_values_without_panic() {
    let ctx = egui::Context::default();
    let theme = Theme::from_preset(ThemePreset::Noir);
    let mut foldouts = HashMap::new();
    let textures = HashMap::new();
    let cmds = vec![
        GuiCmd {
            id: "__uitk_root__".into(),
            kind: "canvas_begin".into(),
            rect: Some([0.0, 0.0, 400.0, 300.0]),
            value: Value::Bool(true),
            enabled: true,
            ..Default::default()
        },
        GuiCmd {
            id: "nan_rect".into(),
            kind: "rect_fill".into(),
            rect: Some([f32::NAN, 0.0, f32::INFINITY, 20.0]),
            color: Some([1.0, 0.0, 0.0, 1.0]),
            enabled: true,
            ..Default::default()
        },
        GuiCmd {
            id: "nan_mesh".into(),
            kind: "mesh".into(),
            enabled: true,
            mesh: Some(GuiMesh {
                positions: vec![[f32::NAN, 1.0], [10.0, f32::INFINITY], [20.0, 20.0]],
                colors: vec![[255, 255, 255, 255]; 3],
                indices: vec![0, 1, 2],
            }),
            ..Default::default()
        },
        GuiCmd {
            id: "nan_poly".into(),
            kind: "polyline".into(),
            points: vec![[f32::NAN, 0.0], [10.0, 10.0]],
            thickness: f32::NAN,
            enabled: true,
            ..Default::default()
        },
        GuiCmd {
            id: "nan_curve".into(),
            kind: "curve".into(),
            rect: Some([10.0, 10.0, 120.0, 20.0]),
            points: vec![[f32::NAN, 0.5], [0.5, f32::INFINITY]],
            enabled: true,
            ..Default::default()
        },
        GuiCmd {
            id: "extreme_int_slider".into(),
            kind: "int_slider".into(),
            label: "Wide".into(),
            rect: Some([10.0, 40.0, 200.0, 20.0]),
            value: json!(0),
            min: Some(i64::MIN as f64),
            max: Some(i64::MAX as f64),
            enabled: true,
            ..Default::default()
        },
        GuiCmd {
            id: "nan_slider".into(),
            kind: "slider".into(),
            label: "Bad".into(),
            rect: Some([10.0, 70.0, 200.0, 20.0]),
            value: json!(0.5),
            min: Some(f64::NAN),
            max: Some(f64::INFINITY),
            enabled: true,
            ..Default::default()
        },
        GuiCmd {
            id: "__uitk_root_end__".into(),
            kind: "canvas_end".into(),
            enabled: true,
            ..Default::default()
        },
    ];
    let _ = run_test_ui(&ctx, egui::RawInput::default(), |ui| {
        ui.set_width(400.0);
        ui.set_height(300.0);
        let _ = render_gui_stream_with_textures(
            ui,
            &theme,
            "win:uitk:edge",
            &cmds,
            &mut foldouts,
            &textures,
        );
    });
}

#[test]
fn popped_out_secondary_window_hosts_uitk_custom_window_and_dispatches_events() {
    use crate::layout::{EditorDockLayout, EditorTab};
    let mut layout = EditorDockLayout::default();
    let tab = EditorTab::CustomWindow {
        window_id: "win:1:42".into(),
        title: "UITK Node Graph".into(),
    };
    layout.focus_or_open(tab.clone());
    assert!(layout.is_custom_window_visible("win:1:42"));

    // Pop the UI Toolkit EditorWindow tab out into a native E016 secondary OS window.
    let sec_id = layout
        .pop_out_tab(&tab, None)
        .expect("should pop out UITK CustomWindow into secondary window");
    assert!(
        layout.secondary_windows.iter().any(|w| w.id == sec_id),
        "secondary OS window should be registered"
    );
    assert!(
        layout.is_custom_window_visible("win:1:42"),
        "popped-out UITK CustomWindow must stay visible for live stream updates"
    );

    // Render the popped-out UITK stream inside an independent secondary-window egui pass.
    let ctx = egui::Context::default();
    let theme = Theme::from_preset(ThemePreset::Noir);
    let mut foldouts = HashMap::new();
    let textures = HashMap::new();
    let cmds = vec![
        GuiCmd {
            id: "__uitk_root__".into(),
            kind: "canvas_begin".into(),
            rect: Some([0.0, 0.0, 680.0, 460.0]),
            value: Value::Bool(true),
            enabled: true,
            ..Default::default()
        },
        GuiCmd {
            id: "pop_btn".into(),
            kind: "button".into(),
            text: "Run".into(),
            rect: Some([16.0, 16.0, 80.0, 24.0]),
            enabled: true,
            ..Default::default()
        },
        GuiCmd {
            id: "__uitk_root_end__".into(),
            kind: "canvas_end".into(),
            enabled: true,
            ..Default::default()
        },
    ];

    // Warm layout, then click the button inside the popped-out UITK window.
    let _ = run_test_ui(&ctx, egui::RawInput::default(), |ui| {
        ui.set_width(680.0);
        ui.set_height(460.0);
        let ev = render_gui_stream_with_textures(
            ui,
            &theme,
            "win:1:42",
            &cmds,
            &mut foldouts,
            &textures,
        );
        assert!(ev.is_empty());
    });
    let btn_pos = Pos2::new(56.0, 28.0);
    for pressed in [true, false] {
        let mut inp = egui::RawInput::default();
        inp.events.push(egui::Event::PointerMoved(btn_pos));
        inp.events.push(egui::Event::PointerButton {
            pos: btn_pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
        let mut got = Vec::new();
        let _ = run_test_ui(&ctx, inp, |ui| {
            ui.set_width(680.0);
            ui.set_height(460.0);
            got = render_gui_stream_with_textures(
                ui,
                &theme,
                "win:1:42",
                &cmds,
                &mut foldouts,
                &textures,
            );
        });
        if !pressed {
            assert!(
                got.iter()
                    .any(|e| e.control_id == "pop_btn" && e.kind == "click"),
                "clicking inside popped-out UITK window must emit button click event, got {got:?}"
            );
        }
    }
}

#[test]
fn min_max_slider_equal_thumbs_expand_right_and_handle_non_finite_bounds() {
    let ctx = egui::Context::default();
    let theme = Theme::from_preset(ThemePreset::Noir);
    let mut foldouts = HashMap::new();
    let textures = HashMap::new();
    let cmds = vec![
        GuiCmd {
            id: "__canvas__".into(),
            kind: "canvas_begin".into(),
            rect: Some([0.0, 0.0, 300.0, 80.0]),
            enabled: true,
            ..Default::default()
        },
        GuiCmd {
            id: "mm_equal".into(),
            kind: "min_max_slider".into(),
            rect: Some([10.0, 10.0, 200.0, 20.0]),
            value: json!({ "x": 0.0, "y": 0.0 }),
            min: Some(0.0),
            max: Some(10.0),
            enabled: true,
            ..Default::default()
        },
        GuiCmd {
            id: "mm_nan".into(),
            kind: "min_max_slider".into(),
            rect: Some([10.0, 40.0, 200.0, 20.0]),
            value: json!({ "x": "bad", "y": null }),
            min: Some(f64::NAN),
            max: Some(f64::INFINITY),
            enabled: true,
            ..Default::default()
        },
        GuiCmd {
            id: "__canvas_end__".into(),
            kind: "canvas_end".into(),
            enabled: true,
            ..Default::default()
        },
    ];

    let _ = run_test_ui(&ctx, egui::RawInput::default(), |ui| {
        ui.set_width(320.0);
        ui.set_height(100.0);
        let _ =
            render_gui_stream_with_textures(ui, &theme, "mm_test", &cmds, &mut foldouts, &textures);
    });

    let click_right = Pos2::new(160.0, 20.0);
    let mut emitted = Vec::new();
    for pressed in [true, false] {
        let mut inp = egui::RawInput::default();
        inp.events.push(egui::Event::PointerMoved(click_right));
        inp.events.push(egui::Event::PointerButton {
            pos: click_right,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
        let _ = run_test_ui(&ctx, inp, |ui| {
            ui.set_width(320.0);
            ui.set_height(100.0);
            emitted = render_gui_stream_with_textures(
                ui,
                &theme,
                "mm_test",
                &cmds,
                &mut foldouts,
                &textures,
            );
        });
    }
    let ev = emitted
        .iter()
        .find(|e| e.control_id == "mm_equal" && e.kind == "change")
        .expect("clicking right on equal-thumb MinMaxSlider must emit change");
    let lo = ev.value.get("x").and_then(Value::as_f64).unwrap_or(-1.0);
    let hi = ev.value.get("y").and_then(Value::as_f64).unwrap_or(-1.0);
    assert!(lo.is_finite() && hi.is_finite());
    assert!(
        hi > lo + 1.0,
        "expected hi to expand right of lo, got lo={lo} hi={hi}"
    );
}

#[test]
fn transparent_mixed_layout_canvas_skips_outer_chrome_and_clamps_to_available_width() {
    let ctx = egui::Context::default();
    let theme = Theme::from_preset(crate::ThemePreset::Noir);
    let mut foldouts = HashMap::new();
    let textures = HashMap::new();

    // Promoted mixed-layout canvas (explicit transparent background alpha == 0) inside a
    // narrow 180px container: must clamp cleanly without overflowing and skip opaque panel
    // backdrop / outer border strokes.
    let transparent_cmds = vec![
        GuiCmd {
            id: "canvas_0".into(),
            kind: "canvas_begin".into(),
            rect: Some([0.0, 0.0, 320.0, 22.0]),
            color: Some([0.0, 0.0, 0.0, 0.0]),
            enabled: true,
            ..Default::default()
        },
        GuiCmd {
            id: "lbl_0".into(),
            kind: "label".into(),
            text: "Installers".into(),
            rect: Some([4.0, 2.0, 120.0, 18.0]),
            enabled: true,
            ..Default::default()
        },
        GuiCmd {
            id: "btn_add".into(),
            kind: "button".into(),
            rect: Some([150.0, 2.0, 22.0, 18.0]),
            enabled: true,
            ..Default::default()
        },
        GuiCmd {
            id: "canvas_end_0".into(),
            kind: "canvas_end".into(),
            enabled: true,
            ..Default::default()
        },
    ];

    let mut allocated_transparent = Rect::NOTHING;
    let out_transparent = run_test_ui(&ctx, egui::RawInput::default(), |ui| {
        ui.set_max_width(180.0);
        let _ = render_gui_stream_with_textures(
            ui,
            &theme,
            "mixed_canvas",
            &transparent_cmds,
            &mut foldouts,
            &textures,
        );
        allocated_transparent = ui.min_rect();
    });
    assert!(
        allocated_transparent.width() <= 181.0,
        "mixed canvas must clamp to available width 180, got {}",
        allocated_transparent.width()
    );
    assert!(
        allocated_transparent.height() <= 30.0,
        "compact mixed canvas must not inflate vertically, got {}",
        allocated_transparent.height()
    );
    let transparent_rect_shapes = out_transparent
        .shapes
        .iter()
        .filter(|s| matches!(s.shape, egui::Shape::Rect(_)))
        .count();

    // Control: default canvas (color: None) renders the opaque panel fill + outer border.
    let default_cmds = vec![
        GuiCmd {
            id: "canvas_1".into(),
            kind: "canvas_begin".into(),
            rect: Some([0.0, 0.0, 160.0, 60.0]),
            color: None,
            enabled: true,
            ..Default::default()
        },
        GuiCmd {
            id: "canvas_end_1".into(),
            kind: "canvas_end".into(),
            enabled: true,
            ..Default::default()
        },
    ];
    let out_default = run_test_ui(&ctx, egui::RawInput::default(), |ui| {
        ui.set_max_width(180.0);
        let _ = render_gui_stream_with_textures(
            ui,
            &theme,
            "default_canvas",
            &default_cmds,
            &mut foldouts,
            &textures,
        );
    });
    let default_rect_shapes = out_default
        .shapes
        .iter()
        .filter(|s| matches!(s.shape, egui::Shape::Rect(_)))
        .count();
    assert!(
        default_rect_shapes >= 2,
        "control default canvas must paint panel fill and outer border (got {default_rect_shapes})"
    );
    // Transparent canvas with 1 button (fill + border) emits 0 outer canvas rects.
    assert_eq!(
        transparent_rect_shapes, 2,
        "transparent mixed canvas must not add outer panel/border rects beyond its child button"
    );
}
