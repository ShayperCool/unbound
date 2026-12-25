//! UI Toolkit `IPanel` pointer, drag, wheel, keyboard, text, and context-menu event forwarding.

use super::GuiEvent;
use egui::{Pos2, Rect, Ui};
use serde_json::json;

fn egui_modifiers_bits(m: egui::Modifiers) -> i32 {
    let mut bits = 0i32;
    if m.shift {
        bits |= 1;
    }
    if m.ctrl {
        bits |= 2;
    }
    if m.alt {
        bits |= 4;
    }
    if m.command {
        bits |= 8;
    }
    bits
}

fn egui_key_to_unity_keycode(key: egui::Key) -> i32 {
    use egui::Key::*;
    match key {
        ArrowDown => 274,
        ArrowLeft => 276,
        ArrowRight => 275,
        ArrowUp => 273,
        Escape => 27,
        Tab => 9,
        Backspace => 8,
        Enter => 13,
        Space => 32,
        Insert => 277,
        Delete => 127,
        Home => 278,
        End => 279,
        PageUp => 280,
        PageDown => 281,
        Num0 => 48,
        Num1 => 49,
        Num2 => 50,
        Num3 => 51,
        Num4 => 52,
        Num5 => 53,
        Num6 => 54,
        Num7 => 55,
        Num8 => 56,
        Num9 => 57,
        A => 97,
        B => 98,
        C => 99,
        D => 100,
        E => 101,
        F => 102,
        G => 103,
        H => 104,
        I => 105,
        J => 106,
        K => 107,
        L => 108,
        M => 109,
        N => 110,
        O => 111,
        P => 112,
        Q => 113,
        R => 114,
        S => 115,
        T => 116,
        U => 117,
        V => 118,
        W => 119,
        X => 120,
        Y => 121,
        Z => 122,
        F1 => 282,
        F2 => 283,
        F3 => 284,
        F4 => 285,
        F5 => 286,
        F6 => 287,
        F7 => 288,
        F8 => 289,
        F9 => 290,
        F10 => 291,
        F11 => 292,
        F12 => 293,
        _ => 0,
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn collect_uitk_panel_events(
    ui: &Ui,
    canvas_resp: &egui::Response,
    canvas_rect: Rect,
    origin: Pos2,
    suppress_pointer_buttons: bool,
    text_widget_focused: bool,
    forward_wheel: bool,
    events: &mut Vec<GuiEvent>,
) {
    let hovered = canvas_resp.hovered();
    let dragging = canvas_resp.dragged();
    let pointer_over_canvas = hovered || ui.rect_contains_pointer(canvas_rect);
    let mut has_focus = canvas_resp.has_focus();

    let mut request_canvas_focus = false;
    ui.input(|inp| {
        let mods = egui_modifiers_bits(inp.modifiers);
        for ev in &inp.events {
            match ev {
                egui::Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    modifiers,
                } if !suppress_pointer_buttons => {
                    if !((hovered && canvas_rect.contains(*pos)) || dragging) {
                        continue;
                    }
                    if *pressed && *button == egui::PointerButton::Primary {
                        request_canvas_focus = true;
                        has_focus = true;
                    }
                    let local = *pos - origin;
                    let btn = match button {
                        egui::PointerButton::Primary => 0,
                        egui::PointerButton::Secondary => 1,
                        egui::PointerButton::Middle => 2,
                        _ => 0,
                    };
                    let mb = egui_modifiers_bits(*modifiers);
                    events.push(GuiEvent {
                        control_id: "__uitk__".into(),
                        kind: if *pressed {
                            "pointer_down".into()
                        } else {
                            "pointer_up".into()
                        },
                        value: json!({
                            "x": local.x,
                            "y": local.y,
                            "button": btn,
                            "clickCount": 1,
                            "mods": mb,
                        }),
                    });
                    if !*pressed && btn == 1 && hovered && canvas_rect.contains(*pos) {
                        events.push(GuiEvent {
                            control_id: "__uitk__".into(),
                            kind: "context_menu".into(),
                            value: json!({ "x": local.x, "y": local.y, "mods": mb }),
                        });
                    }
                }
                egui::Event::Key {
                    key,
                    pressed,
                    modifiers,
                    ..
                } if has_focus && !text_widget_focused => {
                    let kc = egui_key_to_unity_keycode(*key);
                    if kc != 0 {
                        events.push(GuiEvent {
                            control_id: "__uitk__".into(),
                            kind: if *pressed {
                                "key_down".into()
                            } else {
                                "key_up".into()
                            },
                            value: json!({
                                "keyCode": kc,
                                "char": "",
                                "mods": egui_modifiers_bits(*modifiers),
                            }),
                        });
                    }
                }
                egui::Event::Text(txt) if has_focus && !text_widget_focused && !txt.is_empty() => {
                    events.push(GuiEvent {
                        control_id: "__uitk__".into(),
                        kind: "key_down".into(),
                        value: json!({
                            "keyCode": 0,
                            "char": txt,
                            "mods": mods,
                        }),
                    });
                }
                _ => {}
            }
        }

        if !suppress_pointer_buttons
            && dragging
            && let Some(pos) = inp.pointer.interact_pos()
            && inp.pointer.delta().length_sq() > 0.25
        {
            let local = pos - origin;
            let delta = inp.pointer.delta();
            let mut buttons = 0i32;
            if inp.pointer.primary_down() {
                buttons |= 1;
            }
            if inp.pointer.secondary_down() {
                buttons |= 2;
            }
            if inp.pointer.middle_down() {
                buttons |= 4;
            }
            events.push(GuiEvent {
                control_id: "__uitk__".into(),
                kind: "pointer_move".into(),
                value: json!({
                    "x": local.x,
                    "y": local.y,
                    "dx": delta.x,
                    "dy": delta.y,
                    "buttons": buttons,
                    "mods": mods,
                }),
            });
        }

        if forward_wheel && pointer_over_canvas && inp.smooth_scroll_delta.length_sq() > 0.01 {
            let pos = inp
                .pointer
                .hover_pos()
                .unwrap_or_else(|| canvas_rect.center());
            let local = pos - origin;
            events.push(GuiEvent {
                control_id: "__uitk__".into(),
                kind: "wheel".into(),
                value: json!({
                    "x": local.x,
                    "y": local.y,
                    "dx": -inp.smooth_scroll_delta.x,
                    "dy": -inp.smooth_scroll_delta.y,
                    "mods": mods,
                }),
            });
        }
    });
    if request_canvas_focus {
        canvas_resp.request_focus();
    }
}
