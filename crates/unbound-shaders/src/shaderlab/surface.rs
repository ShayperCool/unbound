//! Surface-shader `#pragma surface` parsing and generated-pass render states.

use super::types::{States, Value};

/// Words after `#pragma surface` on the first uncommented `#pragma surface` line of `code`
/// (`[surf, model, options...]`), or `None` when absent.
pub(super) fn surface_pragma_words(code: &str) -> Option<Vec<String>> {
    let mut in_block_comment = false;
    for raw_line in code.lines() {
        let mut clean = String::with_capacity(raw_line.len());
        let bytes = raw_line.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if in_block_comment {
                if i + 1 < bytes.len() && bytes[i] == b'*' && bytes[i + 1] == b'/' {
                    in_block_comment = false;
                    clean.push(' ');
                    i += 2;
                } else {
                    i += 1;
                }
                continue;
            }
            if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'/' {
                break;
            }
            if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
                in_block_comment = true;
                i += 2;
                continue;
            }
            let ch = raw_line[i..].chars().next().unwrap();
            clean.push(ch);
            i += ch.len_utf8();
        }
        if let Some(rest) = clean.trim().strip_prefix('#') {
            let mut words = rest.trim_start().split_whitespace();
            if words.next() == Some("pragma") && words.next() == Some("surface") {
                return Some(words.map(String::from).collect());
            }
        }
    }
    None
}

/// The states a surface shader's `#pragma surface` options give its generated forward pass:
/// alpha blending (premultiplied with physically based lighting), decals.
pub(super) fn surface_states(code: &str) -> States {
    let mut states = States::default();
    let Some(words) = surface_pragma_words(code) else {
        return states;
    };
    let model = words.get(1).map(String::as_str).unwrap_or("");
    let physical = model.starts_with("Standard");
    let word = |w: &str| Value::Word(w.into());
    let fade = vec![word("SrcAlpha"), word("OneMinusSrcAlpha")];
    let premul = vec![word("One"), word("OneMinusSrcAlpha")];
    for option in words.iter().skip(2).map(String::as_str) {
        let blend = match option {
            "alpha" | "alpha:auto" if physical => Some(premul.clone()),
            "alpha" | "alpha:auto" | "alpha:fade" | "alpha:blend" | "decal:blend" => {
                Some(fade.clone())
            }
            "alpha:premul" => Some(premul.clone()),
            "decal:add" => Some(vec![word("One"), word("One")]),
            _ => None,
        };
        if let Some(blend) = blend {
            // Unity's generated pass: `ZWrite Off Blend ... ColorMask RGB`.
            states.blend = Some(blend);
            states.zwrite = Some(word("Off"));
            states.color_mask = Some(word("RGB"));
            if option.starts_with("decal") {
                states.offset = Some([Value::Num(-1.0), Value::Num(-1.0)]);
            }
        } else if option
            .strip_prefix("alphatest:")
            .is_some_and(|v| !v.is_empty())
        {
            // Unity 6000.0.71f1's generated cutout pass preserves destination alpha
            // (`ColorMask RGB`), even when combined with `keepalpha`.
            states.color_mask = Some(word("RGB"));
        }
    }
    states.tags.insert("LightMode".into(), "ForwardBase".into());
    states
}

/// The states of a surface shader's generated forward add pass (None with `noforwardadd`):
/// additive (`Blend One One`, `SrcAlpha One` when alpha fades), no depth writes.
pub(super) fn surface_add_states(code: &str) -> Option<States> {
    let words = surface_pragma_words(code)?;
    if words.iter().skip(2).any(|w| w == "noforwardadd") {
        return None;
    }
    let model = words.get(1).map(String::as_str).unwrap_or("");
    let physical = model.starts_with("Standard");
    let word = |w: &str| Value::Word(w.into());
    let fade = words.iter().skip(2).any(|w| {
        matches!(w.as_str(), "alpha:fade" | "alpha:blend" | "decal:blend")
            || (!physical && matches!(w.as_str(), "alpha" | "alpha:auto"))
    });
    let rgb_mask = words.iter().skip(2).any(|w| {
        matches!(
            w.as_str(),
            "alpha"
                | "alpha:auto"
                | "alpha:fade"
                | "alpha:blend"
                | "alpha:premul"
                | "decal:blend"
                | "decal:add"
        ) || w.strip_prefix("alphatest:").is_some_and(|v| !v.is_empty())
    });
    let mut states = States::default();
    states.blend = Some(if fade {
        vec![word("SrcAlpha"), word("One")]
    } else {
        vec![word("One"), word("One")]
    });
    states.zwrite = Some(word("Off"));
    if rgb_mask {
        states.color_mask = Some(word("RGB"));
    }
    states.tags.insert("LightMode".into(), "ForwardAdd".into());
    Some(states)
}

/// The states of a surface shader's generated `ShadowCaster` pass (`addshadow`): depth writes on
/// and `LEqual` depth test, matching Unity 6000.0.71f1 even when the SubShader sets `ZWrite Off`.
pub(super) fn surface_shadow_states() -> States {
    let word = |w: &str| Value::Word(w.into());
    let mut states = States::default();
    states.zwrite = Some(word("On"));
    states.ztest = Some(word("LEqual"));
    states
        .tags
        .insert("LightMode".into(), "ShadowCaster".into());
    states
}

/// The states of a surface shader's generated `Deferred` pass: opaque G-buffer fill.
pub(super) fn surface_deferred_states() -> States {
    let mut states = States::default();
    states.tags.insert("LightMode".into(), "Deferred".into());
    states
}

/// The states of a surface shader's generated `Meta` pass: lightmap/GI baking uses `Cull Off`.
pub(super) fn surface_meta_states() -> States {
    let word = |w: &str| Value::Word(w.into());
    let mut states = States::default();
    states.cull = Some(word("Off"));
    states.tags.insert("LightMode".into(), "Meta".into());
    states
}

/// The states of a surface shader's generated `MotionVectors` pass: writes velocity without depth writes.
pub(super) fn surface_motion_vectors_states() -> States {
    let word = |w: &str| Value::Word(w.into());
    let mut states = States::default();
    states.zwrite = Some(word("Off"));
    states
        .tags
        .insert("LightMode".into(), "MotionVectors".into());
    states
}
