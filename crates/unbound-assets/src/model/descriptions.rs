//! Camera descriptions, light descriptions, and animated user properties imported from FBX files
//! (matches the Unity 6000.0.71f1 Editor, `tests/projects/assetpostprocessors2`).
use super::{CurveKey, FileId, take_span};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Named properties of a camera or light node as the FBX file describes it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct NodeDescription {
    pub floats: Vec<(String, f32)>,
    pub ints: Vec<(String, i32)>,
    pub vectors: Vec<(String, [f32; 4])>,
    pub strings: Vec<(String, String)>,
}

impl NodeDescription {
    pub fn float(&self, name: &str) -> Option<f32> {
        self.floats.iter().find(|(n, _)| n == name).map(|(_, v)| *v)
    }

    pub fn int(&self, name: &str) -> Option<i32> {
        self.ints.iter().find(|(n, _)| n == name).map(|(_, v)| *v)
    }

    pub fn vector(&self, name: &str) -> Option<[f32; 4]> {
        self.vectors
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| *v)
    }

    pub fn string(&self, name: &str) -> Option<&str> {
        self.strings
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }

    fn set_float(&mut self, name: &str, value: f32) {
        if let Some(entry) = self.floats.iter_mut().find(|(n, _)| n == name) {
            entry.1 = value;
        } else {
            self.floats.push((name.to_string(), value));
        }
    }

    fn set_int(&mut self, name: &str, value: i32) {
        if let Some(entry) = self.ints.iter_mut().find(|(n, _)| n == name) {
            entry.1 = value;
        } else {
            self.ints.push((name.to_string(), value));
        }
    }

    fn set_vector(&mut self, name: &str, value: [f32; 4]) {
        if let Some(entry) = self.vectors.iter_mut().find(|(n, _)| n == name) {
            entry.1 = value;
        } else {
            self.vectors.push((name.to_string(), value));
        }
    }

    fn set_string(&mut self, name: &str, value: String) {
        if let Some(entry) = self.strings.iter_mut().find(|(n, _)| n == name) {
            entry.1 = value;
        } else {
            self.strings.push((name.to_string(), value));
        }
    }

    fn has(&self, name: &str) -> bool {
        self.float(name).is_some()
            || self.int(name).is_some()
            || self.vector(name).is_some()
            || self.string(name).is_some()
    }
}

pub type CameraDescription = NodeDescription;
pub type LightDescription = NodeDescription;

/// An imported `Camera` component on a model node, with the [`CameraDescription`] passed to
/// `AssetPostprocessor.OnPreprocessCameraDescription`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelCamera {
    pub file_id: FileId,
    pub orthographic: bool,
    pub near_clip_plane: f32,
    pub far_clip_plane: f32,
    pub field_of_view: f32,
    pub orthographic_size: f32,
    pub use_physical_properties: bool,
    pub focal_length: f32,
    pub sensor_size: [f32; 2],
    pub lens_shift: [f32; 2],
    pub focus_distance: f32,
    pub gate_fit: i32,
    pub description: CameraDescription,
}

/// An imported `Light` component on a model node, with the [`LightDescription`] passed to
/// `AssetPostprocessor.OnPreprocessLightDescription`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelLight {
    pub file_id: FileId,
    /// Unity `LightType`: 0 Spot, 1 Directional, 2 Point, 3 Rectangle.
    pub light_type: i32,
    pub color: [f32; 4],
    pub intensity: f32,
    pub range: f32,
    pub spot_angle: f32,
    /// Unity `LightShadows`: 0 None, 1 Hard, 2 Soft.
    pub shadows: i32,
    pub description: LightDescription,
}

/// Summary of an animation take present in the model file, exposed to
/// `ModelImporter.defaultClipAnimations`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelTakeInfo {
    pub name: String,
    pub first_frame: f32,
    pub last_frame: f32,
    pub sample_rate: f32,
}

/// One animated user-defined property curve on a model node for a take, passed to
/// `AssetPostprocessor.OnPostprocessGameObjectWithAnimatedUserProperties`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AnimatedUserProperty {
    pub node: u32,
    pub take: String,
    pub name: String,
    pub keys: Vec<CurveKey>,
}

const MM_PER_INCH: f32 = 25.4;

/// FBX `FbxCamera` default float properties.
const CAMERA_FLOAT_DEFAULTS: &[(&str, f32)] = &[
    ("NearPlane", 10.0),
    ("FarPlane", 4000.0),
    ("FieldOfView", 25.115),
    ("FieldOfViewX", 40.0),
    ("FieldOfViewY", 40.0),
    ("FocalLength", 34.893_276),
    ("FilmWidth", 0.816),
    ("FilmHeight", 0.612),
    ("FilmAspectRatio", 1.333_333_4),
    ("FilmOffsetX", 0.0),
    ("FilmOffsetY", 0.0),
    ("FocusDistance", 200.0),
    ("OrthoZoom", 1.0),
    ("AspectWidth", 320.0),
    ("AspectHeight", 200.0),
    ("PixelAspectRatio", 1.0),
    ("FilmSqueezeRatio", 1.0),
    ("PreScale", 1.0),
    ("Roll", 0.0),
];

/// FBX `FbxCamera` default integer/enum/bool properties.
const CAMERA_INT_DEFAULTS: &[(&str, i32)] = &[
    ("CameraProjectionType", 0),
    ("ApertureMode", 2),
    ("GateFit", 0),
    ("AspectRatioMode", 0),
    ("CameraFormat", 0),
    ("FilmFormatIndex", 0),
    ("UseDepthOfField", 0),
];

/// FBX `FbxCamera` default vector properties.
const CAMERA_VECTOR_DEFAULTS: &[(&str, [f32; 4])] = &[
    ("Position", [0.0, 0.0, -50.0, 1.0]),
    ("UpVector", [0.0, 1.0, 0.0, 1.0]),
    ("InterestPosition", [0.0, 0.0, 0.0, 1.0]),
    ("BackgroundColor", [0.63, 0.63, 0.63, 1.0]),
];

/// FBX `FbxLight` default float properties.
const LIGHT_FLOAT_DEFAULTS: &[(&str, f32)] = &[
    ("Intensity", 100.0),
    ("OuterAngle", 45.0),
    ("InnerAngle", 0.0),
    ("FarAttenuationEnd", 0.0),
    ("FarAttenuationStart", 0.0),
    ("NearAttenuationEnd", 0.0),
    ("NearAttenuationStart", 0.0),
    ("DecayStart", 0.0),
    ("Fog", 50.0),
];

/// FBX `FbxLight` default integer/enum/bool properties.
const LIGHT_INT_DEFAULTS: &[(&str, i32)] = &[
    ("LightType", 0),
    ("CastLight", 1),
    ("CastShadows", 0),
    ("DecayType", 0),
    ("EnableNearAttenuation", 0),
    ("EnableFarAttenuation", 0),
    ("AreaLightShape", 0),
];

/// FBX `FbxLight` default vector properties.
const LIGHT_VECTOR_DEFAULTS: &[(&str, [f32; 4])] = &[
    ("Color", [1.0, 1.0, 1.0, 1.0]),
    ("ShadowColor", [0.0, 0.0, 0.0, 1.0]),
];

fn insert_fbx_prop(desc: &mut NodeDescription, prop: &ufbx::Prop) {
    use ufbx::PropType as T;
    let name = prop.name.as_ref();
    let v = &prop.value_vec4;
    match prop.type_ {
        T::Number | T::Distance => desc.set_float(name, v.x as f32),
        T::Integer | T::Boolean => desc.set_int(name, prop.value_int as i32),
        T::ColorWithAlpha => {
            desc.set_vector(name, [v.x as f32, v.y as f32, v.z as f32, v.w as f32])
        }
        T::Vector | T::Color | T::Translation | T::Rotation | T::Scaling => {
            desc.set_vector(name, [v.x as f32, v.y as f32, v.z as f32, 1.0])
        }
        T::String => desc.set_string(name, prop.value_str.to_string()),
        T::Unknown => {
            let has = |flag: ufbx::PropFlags| (prop.flags & flag).any();
            if has(ufbx::PropFlags::VALUE_STR) {
                desc.set_string(name, prop.value_str.to_string());
            } else if has(ufbx::PropFlags::VALUE_VEC3) || has(ufbx::PropFlags::VALUE_VEC4) {
                desc.set_vector(name, [v.x as f32, v.y as f32, v.z as f32, 1.0]);
            } else if has(ufbx::PropFlags::VALUE_REAL) {
                desc.set_float(name, v.x as f32);
            } else if has(ufbx::PropFlags::VALUE_INT) {
                desc.set_int(name, prop.value_int as i32);
            }
        }
        _ => {}
    }
}

fn populate_props(desc: &mut NodeDescription, props: &ufbx::Props) {
    let synthetic = |p: &ufbx::Prop| p.flags.has_any(ufbx::PropFlags::SYNTHETIC);
    if let Some(defaults) = props.defaults.as_ref() {
        for prop in defaults.props.iter() {
            if !synthetic(prop) && !desc.has(prop.name.as_ref()) {
                insert_fbx_prop(desc, prop);
            }
        }
    }
    for prop in props.props.iter() {
        if !synthetic(prop) {
            insert_fbx_prop(desc, prop);
        }
    }
}

/// Extracts a [`ModelCamera`] and its [`CameraDescription`] from a ufbx camera attribute.
///
/// `unit_scale_factor` is the FBX file's `UnitScaleFactor` (100 for metres, 1 for centimetres);
/// FBX converts `NearPlane` and `FarPlane` to centimetre units before Unity multiplies by `scale`.
pub fn extract_camera(
    camera: &ufbx::Camera,
    scale: f32,
    unit_scale_factor: f32,
    import_physical: bool,
    file_id: FileId,
) -> ModelCamera {
    let mut desc = CameraDescription::default();
    for &(name, val) in CAMERA_FLOAT_DEFAULTS {
        desc.set_float(name, val);
    }
    for &(name, val) in CAMERA_INT_DEFAULTS {
        desc.set_int(name, val);
    }
    for &(name, val) in CAMERA_VECTOR_DEFAULTS {
        desc.set_vector(name, val);
    }
    populate_props(&mut desc, &camera.element.props);

    let plane_unit = if unit_scale_factor > 0.0 {
        unit_scale_factor
    } else {
        1.0
    };
    if let Some(near) = desc.float("NearPlane") {
        desc.set_float("NearPlane", near * plane_unit);
    }
    if let Some(far) = desc.float("FarPlane") {
        desc.set_float("FarPlane", far * plane_unit);
    }

    let near_raw = desc.float("NearPlane").unwrap_or(0.0);
    let near_clip_plane = if near_raw > 0.0 {
        near_raw * scale
    } else {
        0.3
    };
    let far_raw = desc.float("FarPlane").unwrap_or(0.0);
    let far_clip_plane = if far_raw > 0.0 {
        far_raw * scale
    } else {
        1000.0
    };
    let orthographic = desc.int("CameraProjectionType").unwrap_or(0) == 1;
    let aperture_mode = desc.int("ApertureMode").unwrap_or(2);
    let film_width = desc.float("FilmWidth").unwrap_or(0.816);
    let film_height = desc.float("FilmHeight").unwrap_or(0.612);
    let focal_length = desc.float("FocalLength").unwrap_or(34.893_276);
    let field_of_view = camera_fov(&desc, aperture_mode, film_width, film_height, focal_length);

    let pos = desc.vector("Position").unwrap_or([0.0, 0.0, 0.0, 1.0]);
    let interest = desc
        .vector("InterestPosition")
        .unwrap_or([0.0, 0.0, 0.0, 1.0]);
    let dx = interest[0] - pos[0];
    let dy = interest[1] - pos[1];
    let dz = interest[2] - pos[2];
    let dist = (dx * dx + dy * dy + dz * dz).sqrt();
    let orthographic_size = if dist > 0.0 {
        (field_of_view * 0.5).to_radians().tan() * dist * scale
    } else {
        5.0
    };

    let use_physical_properties = import_physical && aperture_mode == 3;
    let sensor_size = [film_width * MM_PER_INCH, film_height * MM_PER_INCH];
    let film_offset_x = desc.float("FilmOffsetX").unwrap_or(0.0);
    let film_offset_y = desc.float("FilmOffsetY").unwrap_or(0.0);
    let lens_shift = [
        if film_width.abs() > 1e-12 {
            film_offset_x / film_width
        } else {
            0.0
        },
        if film_height.abs() > 1e-12 {
            film_offset_y / film_height
        } else {
            0.0
        },
    ];
    let focus_distance = desc.float("FocusDistance").unwrap_or(10.0);
    let gate_fit = desc.int("GateFit").unwrap_or(0).clamp(0, 4);

    ModelCamera {
        file_id,
        orthographic,
        near_clip_plane,
        far_clip_plane,
        field_of_view,
        orthographic_size,
        use_physical_properties,
        focal_length,
        sensor_size,
        lens_shift,
        focus_distance,
        gate_fit,
        description: desc,
    }
}

fn camera_fov(
    desc: &CameraDescription,
    aperture_mode: i32,
    film_width: f32,
    film_height: f32,
    focal_length: f32,
) -> f32 {
    match aperture_mode {
        // Horizontal and Vertical
        0 => desc.float("FieldOfViewY").unwrap_or(60.0),
        // Horizontal
        1 => {
            let fov_h = desc.float("FieldOfView").unwrap_or(60.0);
            let half_w = film_width * MM_PER_INCH * 0.5;
            let half_h = film_height * MM_PER_INCH * 0.5;
            let tan_h = (fov_h * 0.5).to_radians().tan();
            if tan_h.abs() > 1e-12 && half_w.abs() > 1e-12 {
                let focal = half_w / tan_h;
                2.0 * (half_h / focal).atan().to_degrees()
            } else {
                60.0
            }
        }
        // Vertical
        2 => desc.float("FieldOfView").unwrap_or(60.0),
        // FocalLength
        3 => {
            if focal_length > 0.0 {
                2.0 * ((film_height * MM_PER_INCH / focal_length) * 0.5)
                    .atan()
                    .to_degrees()
            } else {
                60.0
            }
        }
        _ => desc.float("FieldOfView").unwrap_or(60.0),
    }
}

/// Extracts a [`ModelLight`] and its [`LightDescription`] from a ufbx light attribute.
pub fn extract_light(light: &ufbx::Light, scale: f32, file_id: FileId) -> ModelLight {
    let mut desc = LightDescription::default();
    for &(name, val) in LIGHT_FLOAT_DEFAULTS {
        desc.set_float(name, val);
    }
    for &(name, val) in LIGHT_INT_DEFAULTS {
        desc.set_int(name, val);
    }
    for &(name, val) in LIGHT_VECTOR_DEFAULTS {
        desc.set_vector(name, val);
    }
    populate_props(&mut desc, &light.element.props);

    // FBX LightType: 0 Point, 1 Directional, 2 Spot, 3 Area.
    // Unity LightType: 0 Spot, 1 Directional, 2 Point, 3 Rectangle.
    let light_type = match desc.int("LightType").unwrap_or(0) {
        1 => 1, // Directional
        2 => 0, // Spot
        3 => 3, // Area / Rectangle
        _ => 2, // Point
    };
    let intensity = desc.float("Intensity").unwrap_or(100.0) * 0.01;
    let c = desc.vector("Color").unwrap_or([1.0, 1.0, 1.0, 1.0]);
    let color = [c[0], c[1], c[2], 1.0];
    let shadows = if desc.int("CastShadows").unwrap_or(0) != 0 {
        1 // Hard
    } else {
        0 // None
    };
    let far_end = desc.float("FarAttenuationEnd").unwrap_or(0.0);
    let range = if far_end > 0.0 {
        (far_end * scale).max(0.0)
    } else {
        10.0
    };
    let outer = desc.float("OuterAngle").unwrap_or(0.0);
    let spot_angle = if outer > 0.0 {
        outer.clamp(1.0, 179.0)
    } else {
        30.0
    };

    ModelLight {
        file_id,
        light_type,
        color,
        intensity,
        range,
        spot_angle,
        shadows,
        description: desc,
    }
}

/// Extracts take metadata (name, frame range, sample rate) from an FBX scene.
pub fn extract_takes(scene: &ufbx::Scene) -> Vec<ModelTakeInfo> {
    let fps = if scene.settings.frames_per_second > 0.0 {
        scene.settings.frames_per_second
    } else {
        30.0
    };
    scene
        .anim_stacks
        .iter()
        .map(|stack| {
            let (begin, end) = take_span(scene, stack);
            ModelTakeInfo {
                name: stack.element.name.to_string(),
                first_frame: (begin * fps) as f32,
                last_frame: (end * fps) as f32,
                sample_rate: fps as f32,
            }
        })
        .collect()
}

/// Extracts animated user-defined property curves for all takes in `scene` when
/// `importAnimatedCustomProperties` is enabled.
///
/// Only properties flagged `USER_DEFINED` (FBX `U` / `A+U`) with an attached animation curve are
/// included; non-user animatable properties (`A` alone) are excluded (matches Unity 6000.0.71f1,
/// `tests/projects/assetpostprocessors2`).
pub fn extract_animated_user_properties(
    scene: &ufbx::Scene,
    sources: &[&ufbx::Node],
    file_order: &[u32],
    prop_order: &HashMap<u32, Vec<String>>,
) -> Vec<AnimatedUserProperty> {
    let mut out = Vec::new();
    for stack in scene.anim_stacks.iter() {
        let take_name = stack.element.name.to_string();
        let (begin, _end) = take_span(scene, stack);
        for &node_index in file_order {
            let Some(node) = sources.get(node_index as usize) else {
                continue;
            };
            let mut user_props: Vec<&ufbx::Prop> = node
                .element
                .props
                .props
                .iter()
                .filter(|p| (p.flags & ufbx::PropFlags::USER_DEFINED).any())
                .collect();
            if user_props.is_empty() {
                continue;
            }
            if let Some(order) = prop_order.get(&node.element.element_id) {
                user_props.sort_by_key(|p| {
                    order
                        .iter()
                        .position(|n| n.as_str() == p.name.as_ref())
                        .unwrap_or(usize::MAX)
                });
            }
            for prop in user_props {
                let prop_name = prop.name.as_ref();
                let curve = stack.layers.iter().find_map(|layer| {
                    let anim_prop = ufbx::find_anim_prop(layer, &node.element, prop_name)?;
                    anim_prop.anim_value.curves[0].as_deref()
                });
                let Some(curve) = curve else {
                    continue;
                };
                if curve.keyframes.is_empty() {
                    continue;
                }
                let keys = extract_curve_keys(curve, begin);
                out.push(AnimatedUserProperty {
                    node: node_index,
                    take: take_name.clone(),
                    name: prop_name.to_string(),
                    keys,
                });
            }
        }
    }
    out
}

fn extract_curve_keys(curve: &ufbx::AnimCurve, take_begin: f64) -> Vec<CurveKey> {
    let kfs = &curve.keyframes;
    let n = kfs.len();
    let mut keys = Vec::with_capacity(n);
    for (i, kf) in kfs.iter().enumerate() {
        let t = (kf.time - take_begin) as f32;
        let v = kf.value as f32;
        let in_slope = if i > 0 {
            let dt = (kf.time - kfs[i - 1].time) as f32;
            if dt.abs() > 1e-6 {
                (v - kfs[i - 1].value as f32) / dt
            } else {
                0.0
            }
        } else {
            0.0
        };
        let out_slope = if i + 1 < n {
            let dt = (kfs[i + 1].time - kf.time) as f32;
            if dt.abs() > 1e-6 {
                (kfs[i + 1].value as f32 - v) / dt
            } else {
                0.0
            }
        } else {
            0.0
        };
        keys.push(CurveKey {
            time: t,
            value: v,
            in_slope,
            out_slope,
            tangent_mode: 0,
            weighted_mode: 0,
            in_weight: 0.333_333_34,
            out_weight: 0.333_333_34,
        });
    }
    keys
}

/// Evaluates a piecewise-linear curve at `t` (clamped to endpoints).
fn eval_curve(keys: &[CurveKey], t: f32) -> f32 {
    if keys.is_empty() {
        return 0.0;
    }
    if t <= keys[0].time {
        return keys[0].value;
    }
    let last = &keys[keys.len() - 1];
    if t >= last.time {
        return last.value;
    }
    for w in keys.windows(2) {
        let (a, b) = (&w[0], &w[1]);
        if t <= b.time {
            let dt = b.time - a.time;
            if dt.abs() <= 1e-6 {
                return b.value;
            }
            let u = (t - a.time) / dt;
            return a.value + (b.value - a.value) * u;
        }
    }
    last.value
}

/// Slices a take-relative curve to `[clip_start, clip_end]` and shifts timestamps by `-clip_start`.
pub fn slice_curve_keys(keys: &[CurveKey], clip_start: f32, clip_end: f32) -> Vec<CurveKey> {
    if keys.is_empty() || clip_end < clip_start {
        return Vec::new();
    }
    const EPS: f32 = 1e-5;
    let mut pts: Vec<(f32, f32)> = Vec::new();
    let has_start = keys.iter().any(|k| (k.time - clip_start).abs() <= EPS);
    if !has_start {
        pts.push((0.0, eval_curve(keys, clip_start)));
    }
    for k in keys {
        if k.time >= clip_start - EPS && k.time <= clip_end + EPS {
            let t = (k.time - clip_start).max(0.0);
            if pts.last().is_none_or(|&(pt, _)| (t - pt).abs() > EPS) {
                pts.push((t, k.value));
            }
        }
    }
    let duration = (clip_end - clip_start).max(0.0);
    if duration > EPS
        && pts
            .last()
            .is_none_or(|&(pt, _)| (duration - pt).abs() > EPS)
    {
        pts.push((duration, eval_curve(keys, clip_end)));
    }
    let n = pts.len();
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let (t, v) = pts[i];
        let in_slope = if i > 0 {
            let dt = t - pts[i - 1].0;
            if dt.abs() > 1e-6 {
                (v - pts[i - 1].1) / dt
            } else {
                0.0
            }
        } else {
            0.0
        };
        let out_slope = if i + 1 < n {
            let dt = pts[i + 1].0 - t;
            if dt.abs() > 1e-6 {
                (pts[i + 1].1 - v) / dt
            } else {
                0.0
            }
        } else {
            0.0
        };
        out.push(CurveKey {
            time: t,
            value: v,
            in_slope,
            out_slope,
            tangent_mode: 0,
            weighted_mode: 0,
            in_weight: 0.333_333_34,
            out_weight: 0.333_333_34,
        });
    }
    out
}
