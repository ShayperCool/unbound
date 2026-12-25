//! Pure property value parsers, label formatters, enum option tables, and override helpers.

use crate::state::SerializedProp;
use serde_json::Value;
use std::collections::HashSet;

/// Computes the Unity-style summary label for a `[Flags]` enum bitmask dropdown.
pub fn flags_enum_summary(mask: i64, names: &[String], values: &[i64]) -> String {
    if mask == 0 {
        if let Some(pos) = values.iter().position(|&v| v == 0)
            && let Some(n) = names.get(pos)
        {
            return n.clone();
        }
        return "Nothing".into();
    }
    if mask == -1 {
        return "Everything".into();
    }
    let all_bits: i64 = values
        .iter()
        .copied()
        .filter(|&v| v != -1)
        .fold(0i64, |acc, v| acc | v);
    if all_bits != 0 && (mask & all_bits) == all_bits {
        return "Everything".into();
    }
    if let Some(pos) = values.iter().position(|&v| v == mask)
        && let Some(n) = names.get(pos)
    {
        return n.clone();
    }
    let mut matched = Vec::new();
    for (name, &val) in names.iter().zip(values.iter()) {
        if val != 0 && val != -1 && (mask & val) == val {
            matched.push(name.as_str());
        }
    }
    match matched.len() {
        0 => format!("Mixed ({mask})"),
        1 => matched[0].to_string(),
        _ => "Mixed...".into(),
    }
}

/// Converts a Unity serialized property name (e.g. `m_LocalPosition`, `useGravity`)
/// into a human-readable Inspector label (`Local Position`, `Use Gravity`).
pub fn pretty_prop_label(raw: &str) -> String {
    let trimmed = raw
        .strip_prefix("m_")
        .or_else(|| raw.strip_prefix('_'))
        .unwrap_or(raw);
    if trimmed.is_empty() {
        return raw.to_string();
    }
    let mut out = String::with_capacity(trimmed.len() + 4);
    let chars: Vec<char> = trimmed.chars().collect();
    for (i, &ch) in chars.iter().enumerate() {
        if ch == '_' {
            if !out.ends_with(' ') && !out.is_empty() {
                out.push(' ');
            }
            continue;
        }
        if i == 0 {
            for upper in ch.to_uppercase() {
                out.push(upper);
            }
            continue;
        }
        let prev = chars[i - 1];
        let next = chars.get(i + 1).copied();
        let boundary = (ch.is_uppercase() && prev.is_lowercase())
            || (ch.is_uppercase() && prev.is_uppercase() && next.is_some_and(char::is_lowercase))
            || (ch.is_ascii_digit() && prev.is_alphabetic());
        if boundary && !out.ends_with(' ') {
            out.push(' ');
        }
        out.push(ch);
    }
    out
}

/// Checks if `prop_path` (or any compound sub-field such as `m_Color.r`) is in `overridden_paths`.
pub fn is_path_overridden(overridden: Option<&HashSet<String>>, prop_path: &str) -> bool {
    let Some(set) = overridden else {
        return false;
    };
    if set.contains(prop_path) {
        return true;
    }
    set.iter().any(|entry| {
        entry
            .strip_prefix(prop_path)
            .is_some_and(|rest| rest.starts_with('.'))
    })
}

pub(super) fn is_unit_range_prop_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("alpha")
        || lower.contains("volume")
        || lower.contains("metallic")
        || lower.contains("smoothness")
        || lower.contains("glossiness")
        || lower.contains("opacity")
        || lower.contains("spatialblend")
        || lower.contains("fillamount")
        || lower.contains("normalized")
}

pub(super) fn clean_object_type_name(raw: &str) -> String {
    let s = raw.trim();
    if let Some(inner) = s.strip_prefix("PPtr<$").and_then(|r| r.strip_suffix('>')) {
        return inner.to_string();
    }
    if let Some(inner) = s.strip_prefix("PPtr<").and_then(|r| r.strip_suffix('>')) {
        return inner.to_string();
    }
    if s.is_empty() {
        "Object".to_string()
    } else {
        s.rsplit('.').next().unwrap_or(s).to_string()
    }
}

pub(super) fn layer_mask_summary(mask: i32, layers: &[(i32, String)]) -> String {
    if mask == 0 {
        return "Nothing".to_string();
    }
    if mask == -1 {
        return "Everything".to_string();
    }
    let mut names = Vec::new();
    for &(idx, ref name) in layers {
        if (0..32).contains(&idx) && (mask & (1i32 << idx)) != 0 {
            names.push(name.as_str());
            if names.len() >= 3 {
                break;
            }
        }
    }
    if names.is_empty() {
        format!("Mixed (0x{mask:X})")
    } else {
        names.join(", ")
    }
}

pub(super) fn enum_options_for_prop(prop: &SerializedProp) -> Vec<String> {
    if let Some(arr) = prop.value.get("enumNames").and_then(|v| v.as_array()) {
        let names: Vec<String> = arr
            .iter()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect();
        if !names.is_empty() {
            return names;
        }
    }
    let lower_name = prop.name.to_ascii_lowercase();
    let lower_type = prop.type_name.to_ascii_lowercase();
    let static_opts: &[&str] = if lower_type.contains("skinquality") || lower_name == "m_quality" {
        &["Auto", "Bone1", "Bone2", "Bone4"]
    } else if lower_type.contains("shadowcastingmode") || lower_name.contains("castshadows") {
        &["Off", "On", "TwoSided", "ShadowsOnly"]
    } else if lower_type.contains("lightprobeusage") || lower_name.contains("lightprobeusage") {
        &["Off", "BlendProbes", "UseProxyVolume", "CustomProvided"]
    } else if lower_type.contains("reflectionprobeusage")
        || lower_name.contains("reflectionprobeusage")
    {
        &["Off", "BlendProbes", "BlendProbesAndSkybox", "Simple"]
    } else if lower_type.contains("motionvectorgenerationmode") || lower_name == "m_motionvectors" {
        &["Camera", "Object", "ForceNoMotion"]
    } else if lower_type.contains("receivegi") || lower_name == "m_receivegi" {
        &["Lightmaps", "LightProbes"]
    } else if lower_type.contains("lighttype") {
        &["Spot", "Directional", "Point", "Area"]
    } else if lower_type.contains("lightmapbaketype") || lower_name == "m_lightmapping" {
        &["Realtime", "Baked", "Mixed"]
    } else if lower_type.contains("lightrendermode") {
        &["Auto", "ForcePixel", "ForceVertex"]
    } else if lower_type.contains("lightshadows") || lower_name == "m_shadows" {
        &["None", "Hard", "Soft"]
    } else if lower_type.contains("reflectionprobeclearflags") {
        &["Skybox", "SolidColor"]
    } else if lower_type.contains("cameraclearflags") || lower_name.contains("clearflags") {
        &["Skybox", "SolidColor", "Depth", "Nothing"]
    } else if lower_type.contains("renderingpath") || lower_name == "m_renderingpath" {
        &[
            "UsePlayerSettings",
            "VertexLit",
            "Forward",
            "DeferredLighting",
            "DeferredShading",
        ]
    } else if lower_type.contains("reflectionprobemode") {
        &["Baked", "Realtime", "Custom"]
    } else if lower_type.contains("reflectionproberefreshmode") || lower_name == "m_refreshmode" {
        &["OnAwake", "EveryFrame", "ViaScripting"]
    } else if lower_type.contains("reflectionprobetimeslicingmode")
        || lower_name == "m_timeslicingmode"
    {
        &["AllFacesAtOnce", "IndividualFaces", "NoTimeSlicing"]
    } else if lower_type.contains("rendermode") || lower_name.contains("rendermode") {
        &["ScreenSpaceOverlay", "ScreenSpaceCamera", "WorldSpace"]
    } else if lower_type.contains("collisiondetectionmode2d") {
        &["Discrete", "Continuous"]
    } else if lower_type.contains("collisiondetectionmode")
        || lower_name.contains("collisiondetection")
    {
        &[
            "Discrete",
            "Continuous",
            "ContinuousDynamic",
            "ContinuousSpeculative",
        ]
    } else if lower_type.contains("rigidbodytype2d") || lower_name == "m_bodytype" {
        &["Dynamic", "Kinematic", "Static"]
    } else if lower_type.contains("rigidbodysleepmode2d") || lower_name == "m_sleepingmode" {
        &["NeverSleep", "StartAwake", "StartAsleep"]
    } else if lower_type.contains("rigidbodyinterpolation") || lower_name.contains("interpolate") {
        &["None", "Interpolate", "Extrapolate"]
    } else if lower_type.contains("compositeoperation") || lower_name == "m_compositeoperation" {
        &["None", "Merge", "Intersect", "Difference", "Flip"]
    } else if lower_name == "m_direction" {
        &["X-Axis", "Y-Axis", "Z-Axis"]
    } else if lower_type.contains("rolloffmode") || lower_name.contains("rolloffmode") {
        &["Logarithmic", "Linear", "Custom"]
    } else if lower_type.contains("audiovelocityupdatemode") || lower_name == "m_velocityupdatemode"
    {
        &["Auto", "Fixed", "Dynamic"]
    } else if lower_type.contains("wrapmode") || lower_name.contains("wrapmode") {
        &["Default", "Once", "Loop", "PingPong", "ClampForever"]
    } else if lower_type.contains("scalemode") || lower_name.contains("uiscalemode") {
        &[
            "ConstantPixelSize",
            "ScaleWithScreenSize",
            "ConstantPhysicalSize",
        ]
    } else if lower_name.contains("screenmatchmode") {
        &["MatchWidthOrHeight", "Expand", "Shrink"]
    } else if lower_type.contains("animationcullingtype") {
        &["AlwaysAnimate", "BasedOnRenderers"]
    } else if lower_type.contains("particlesystemcullingmode") {
        &["Automatic", "PauseAndCatchup", "Pause", "AlwaysSimulate"]
    } else if lower_name.contains("cullingmode") {
        &["AlwaysAnimate", "CullUpdateTransforms", "CullCompletely"]
    } else if lower_type.contains("animationupdatemode") {
        &["Normal", "Fixed"]
    } else if lower_name.contains("updatemode") {
        &["Normal", "Fixed", "UnscaledTime"]
    } else if lower_name.contains("drawmode") {
        &["Simple", "Sliced", "Tiled"]
    } else if lower_name.contains("maskinteraction") {
        &["None", "VisibleInsideMask", "VisibleOutsideMask"]
    } else if lower_type.contains("spritesortpoint") || lower_name == "m_spritesortpoint" {
        &["Center", "Pivot"]
    } else if lower_type.contains("linealignment") {
        &["View", "TransformZ"]
    } else if lower_type.contains("linetexturemode") || lower_name == "m_texturemode" {
        &[
            "Stretch",
            "Tile",
            "DistributePerSegment",
            "RepeatPerSegment",
            "Static",
        ]
    } else if lower_type.contains("lodfademode") || lower_name == "m_fademode" {
        &["None", "CrossFade", "SpeedTree"]
    } else if lower_type.contains("particlesystemsimulationspace")
        || lower_name == "simulationspace"
        || lower_name == "movewithtransform"
    {
        &["Local", "World", "Custom"]
    } else if lower_type.contains("particlesystemshapetype") || lower_name == "m_shapetype" {
        &[
            "Sphere",
            "SphereShell",
            "Hemisphere",
            "HemisphereShell",
            "Cone",
            "Box",
            "Mesh",
            "ConeShell",
            "ConeVolume",
            "ConeVolumeShell",
            "Circle",
            "CircleEdge",
            "SingleSidedEdge",
            "MeshRenderer",
            "SkinnedMeshRenderer",
            "BoxShell",
            "BoxEdge",
            "Donut",
            "Rectangle",
            "Sprite",
            "SpriteRenderer",
        ]
    } else if lower_type.contains("particlesystemscalingmode") || lower_name == "scalingmode" {
        &["Hierarchy", "Local", "Shape"]
    } else if lower_type.contains("particlesystemstopaction") || lower_name == "stopaction" {
        &["None", "Disable", "Destroy", "Callback"]
    } else if lower_type.contains("obstacleavoidancetype")
        || lower_name == "m_obstacleavoidancetype"
    {
        &[
            "NoObstacleAvoidance",
            "LowQualityObstacleAvoidance",
            "MedQualityObstacleAvoidance",
            "GoodQualityObstacleAvoidance",
            "HighQualityObstacleAvoidance",
        ]
    } else if lower_type.contains("transition") || lower_name == "m_transition" {
        &["None", "ColorTint", "SpriteSwap", "Animation"]
    } else if lower_type.contains("textanchor") {
        &[
            "UpperLeft",
            "UpperCenter",
            "UpperRight",
            "MiddleLeft",
            "MiddleCenter",
            "MiddleRight",
            "LowerLeft",
            "LowerCenter",
            "LowerRight",
        ]
    } else if lower_type.contains("fontstyle") || lower_name == "m_fontstyle" {
        &["Normal", "Bold", "Italic", "BoldAndItalic"]
    } else if lower_type.contains("horizontalwrapmode") || lower_name == "m_horizontaloverflow" {
        &["Wrap", "Overflow"]
    } else if lower_type.contains("verticalwrapmode") || lower_name == "m_verticaloverflow" {
        &["Truncate", "Overflow"]
    } else if lower_type.contains("blockingobjects") || lower_name == "m_blockingobjects" {
        &["None", "TwoD", "ThreeD", "All"]
    } else if lower_name.contains("fillmethod") {
        &[
            "Horizontal",
            "Vertical",
            "Radial90",
            "Radial180",
            "Radial360",
        ]
    } else if lower_name == "m_type" {
        &["Spot", "Directional", "Point", "Area"]
    } else {
        &[]
    };
    static_opts.iter().map(|s| (*s).to_string()).collect()
}

pub(super) fn enum_values_for_prop(prop: &SerializedProp, option_count: usize) -> Vec<i64> {
    if let Some(arr) = prop.value.get("enumValues").and_then(|v| v.as_array()) {
        let vals: Vec<i64> = arr.iter().filter_map(|x| x.as_i64()).collect();
        if vals.len() == option_count {
            return vals;
        }
    }
    let lower_name = prop.name.to_ascii_lowercase();
    let lower_type = prop.type_name.to_ascii_lowercase();
    if (lower_type.contains("skinquality") || lower_name == "m_quality") && option_count == 4 {
        return vec![0, 1, 2, 4];
    }
    if (lower_type.contains("receivegi") || lower_name == "m_receivegi") && option_count == 2 {
        return vec![1, 2];
    }
    if (lower_type.contains("renderingpath") || lower_name == "m_renderingpath")
        && option_count == 5
    {
        return vec![-1, 0, 1, 2, 3];
    }
    if prop.is_flags_enum {
        (0..option_count).map(|i| 1i64 << (i.min(62))).collect()
    } else {
        (0..option_count).map(|i| i as i64).collect()
    }
}

pub(super) fn infer_json_prop_type(v: &Value) -> &'static str {
    match v {
        Value::Bool(_) => "Boolean",
        Value::Number(n) => {
            if n.is_i64() || n.is_u64() {
                "Integer"
            } else {
                "Float"
            }
        }
        Value::String(_) => "String",
        Value::Object(m) => {
            if m.contains_key("r") && m.contains_key("g") && m.contains_key("b") {
                "Color"
            } else if m.contains_key("x")
                && m.contains_key("y")
                && m.contains_key("z")
                && m.contains_key("w")
            {
                "Vector4"
            } else if m.contains_key("x") && m.contains_key("y") && m.contains_key("z") {
                "Vector3"
            } else if m.contains_key("x") && m.contains_key("y") && m.contains_key("width") {
                "Rect"
            } else if m.contains_key("x") && m.contains_key("y") {
                "Vector2"
            } else if m.contains_key("center") && m.contains_key("size") {
                "Bounds"
            } else if m.contains_key("instanceId") || m.contains_key("assetPath") {
                "ObjectReference"
            } else {
                "Generic"
            }
        }
        _ => "Generic",
    }
}

pub(super) fn compact_value_preview(v: &Value) -> String {
    match v {
        Value::Null => "None".into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.clone(),
        Value::Array(a) => format!("[{} items]", a.len()),
        Value::Object(m) => {
            if let Some(name) = m.get("name").and_then(|x| x.as_str())
                && !name.is_empty()
            {
                return name.to_string();
            }
            format!("{{{} fields}}", m.len())
        }
    }
}

pub(super) fn json_to_vec2(v: &Value) -> [f32; 2] {
    if let Some(arr) = v.as_array() {
        return [
            arr.first().and_then(|x| x.as_f64()).unwrap_or(0.0) as f32,
            arr.get(1).and_then(|y| y.as_f64()).unwrap_or(0.0) as f32,
        ];
    }
    [
        v.get("x").and_then(|x| x.as_f64()).unwrap_or(0.0) as f32,
        v.get("y").and_then(|y| y.as_f64()).unwrap_or(0.0) as f32,
    ]
}

pub(super) fn json_to_ivec2(v: &Value) -> [i32; 2] {
    if let Some(arr) = v.as_array() {
        return [
            arr.first().and_then(|x| x.as_i64()).unwrap_or(0) as i32,
            arr.get(1).and_then(|y| y.as_i64()).unwrap_or(0) as i32,
        ];
    }
    [
        v.get("x").and_then(|x| x.as_i64()).unwrap_or(0) as i32,
        v.get("y").and_then(|y| y.as_i64()).unwrap_or(0) as i32,
    ]
}

pub(super) fn json_to_vec3(v: &Value) -> [f32; 3] {
    if let Some(arr) = v.as_array() {
        return [
            arr.first().and_then(|x| x.as_f64()).unwrap_or(0.0) as f32,
            arr.get(1).and_then(|y| y.as_f64()).unwrap_or(0.0) as f32,
            arr.get(2).and_then(|z| z.as_f64()).unwrap_or(0.0) as f32,
        ];
    }
    [
        v.get("x").and_then(|x| x.as_f64()).unwrap_or(0.0) as f32,
        v.get("y").and_then(|y| y.as_f64()).unwrap_or(0.0) as f32,
        v.get("z").and_then(|z| z.as_f64()).unwrap_or(0.0) as f32,
    ]
}

pub(super) fn json_to_ivec3(v: &Value) -> [i32; 3] {
    if let Some(arr) = v.as_array() {
        return [
            arr.first().and_then(|x| x.as_i64()).unwrap_or(0) as i32,
            arr.get(1).and_then(|y| y.as_i64()).unwrap_or(0) as i32,
            arr.get(2).and_then(|z| z.as_i64()).unwrap_or(0) as i32,
        ];
    }
    [
        v.get("x").and_then(|x| x.as_i64()).unwrap_or(0) as i32,
        v.get("y").and_then(|y| y.as_i64()).unwrap_or(0) as i32,
        v.get("z").and_then(|z| z.as_i64()).unwrap_or(0) as i32,
    ]
}

pub(super) fn json_to_vec4(v: &Value) -> [f32; 4] {
    if let Some(arr) = v.as_array() {
        return [
            arr.first().and_then(|x| x.as_f64()).unwrap_or(0.0) as f32,
            arr.get(1).and_then(|y| y.as_f64()).unwrap_or(0.0) as f32,
            arr.get(2).and_then(|z| z.as_f64()).unwrap_or(0.0) as f32,
            arr.get(3).and_then(|w| w.as_f64()).unwrap_or(0.0) as f32,
        ];
    }
    [
        v.get("x").and_then(|x| x.as_f64()).unwrap_or(0.0) as f32,
        v.get("y").and_then(|y| y.as_f64()).unwrap_or(0.0) as f32,
        v.get("z").and_then(|z| z.as_f64()).unwrap_or(0.0) as f32,
        v.get("w").and_then(|w| w.as_f64()).unwrap_or(0.0) as f32,
    ]
}

pub(super) fn json_to_rect(v: &Value) -> [f32; 4] {
    if let Some(arr) = v.as_array() {
        return [
            arr.first().and_then(|x| x.as_f64()).unwrap_or(0.0) as f32,
            arr.get(1).and_then(|y| y.as_f64()).unwrap_or(0.0) as f32,
            arr.get(2).and_then(|w| w.as_f64()).unwrap_or(0.0) as f32,
            arr.get(3).and_then(|h| h.as_f64()).unwrap_or(0.0) as f32,
        ];
    }
    [
        v.get("x").and_then(|x| x.as_f64()).unwrap_or(0.0) as f32,
        v.get("y").and_then(|y| y.as_f64()).unwrap_or(0.0) as f32,
        v.get("width").and_then(|w| w.as_f64()).unwrap_or(0.0) as f32,
        v.get("height").and_then(|h| h.as_f64()).unwrap_or(0.0) as f32,
    ]
}

pub(super) fn json_to_rgba(v: &Value) -> [f32; 4] {
    if let Some(arr) = v.as_array() {
        return [
            arr.first().and_then(|x| x.as_f64()).unwrap_or(1.0) as f32,
            arr.get(1).and_then(|g| g.as_f64()).unwrap_or(1.0) as f32,
            arr.get(2).and_then(|b| b.as_f64()).unwrap_or(1.0) as f32,
            arr.get(3).and_then(|a| a.as_f64()).unwrap_or(1.0) as f32,
        ];
    }
    [
        v.get("r").and_then(|x| x.as_f64()).unwrap_or(1.0) as f32,
        v.get("g").and_then(|x| x.as_f64()).unwrap_or(1.0) as f32,
        v.get("b").and_then(|x| x.as_f64()).unwrap_or(1.0) as f32,
        v.get("a").and_then(|x| x.as_f64()).unwrap_or(1.0) as f32,
    ]
}

pub(super) fn extract_curve_keys(v: &Value) -> Vec<(f32, f32)> {
    let Some(arr) = v.get("keys").and_then(|k| k.as_array()) else {
        return Vec::new();
    };
    arr.iter()
        .map(|k| {
            (
                k.get("time").and_then(|x| x.as_f64()).unwrap_or(0.0) as f32,
                k.get("value").and_then(|x| x.as_f64()).unwrap_or(0.0) as f32,
            )
        })
        .collect()
}

pub(super) fn extract_gradient_stops(v: &Value) -> Vec<(f32, [f32; 4])> {
    let Some(arr) = v.get("colorKeys").and_then(|k| k.as_array()) else {
        return Vec::new();
    };
    let alpha_keys = v.get("alphaKeys").and_then(|k| k.as_array());
    arr.iter()
        .enumerate()
        .map(|(i, k)| {
            let t = k.get("time").and_then(|x| x.as_f64()).unwrap_or(0.0) as f32;
            let mut rgba = json_to_rgba(k.get("color").unwrap_or(&Value::Null));
            if let Some(a) = alpha_keys
                .and_then(|ak| ak.get(i))
                .and_then(|entry| entry.get("alpha"))
                .and_then(|x| x.as_f64())
            {
                rgba[3] = a as f32;
            }
            (t, rgba)
        })
        .collect()
}
