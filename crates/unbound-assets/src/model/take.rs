use super::axes;
use std::collections::HashSet;

/// A take as its clips use it: the span from [`take_span`], ending at the span's end or at the
/// last key of the curves that overlap it, whichever is earlier. A curve with a single keyframe
/// at `t` spans `[t, t + 1/fps]` (one frame at the scene's frame rate), matching Unity 6000.0.71f1.
#[derive(Clone, Copy)]
pub(super) struct Take<'a> {
    pub(super) stack: &'a ufbx::AnimStack,
    pub(super) begin: f64,
    /// End of the take's curves (used for `__preview__` clips and clamping `clipAnimations`).
    pub(super) end: f64,
    /// End of the default clip generated when `clipAnimations` is empty (`begin` when the take's
    /// own span has zero duration, else `end`).
    pub(super) default_end: f64,
    /// No curve has keys inside the span: the take's clips have no curves.
    pub(super) empty: bool,
}

impl<'a> Take<'a> {
    /// The importer keeps a property's keys where they overlap the span, so the take ends at the
    /// span's end or the last key of the overlapping curves, whichever is earlier; keys all
    /// outside leave the clip empty, and a take without keys makes no clip (matches the Unity
    /// 6000.0.71f1 Editor, tests/projects/modelimport `smoothing.py` takes, TakeTwoLayers: the
    /// span's fallback reads the last layer, the end counts the curves of every layer).
    /// A single-keyframe curve overlapping the span extends by one frame (`1 / fps`), so both
    /// preview clips and non-zero clip ranges (from the take span or `clipAnimations`) receive
    /// a 1-frame constant clip while a zero-duration take without `clipAnimations` produces a
    /// 0-frame empty default clip.
    pub(super) fn new(scene: &ufbx::Scene, stack: &'a ufbx::AnimStack) -> Option<Self> {
        let (begin, span_end) = take_span(scene, stack);
        let fps = if scene.settings.frames_per_second > 0.0 {
            scene.settings.frames_per_second
        } else {
            30.0
        };
        let frame = 1.0 / fps;
        let mut elements = node_elements(scene);
        elements.extend(scene.blend_channels.iter().map(|c| c.element.element_id));
        let mut keyed = false;
        let mut last: Option<f64> = None;
        let curves = stack
            .layers
            .iter()
            .flat_map(|layer| layer.anim_props.iter())
            .filter(|prop| elements.contains(&prop.element.element_id))
            .flat_map(|prop| prop.anim_value.curves.iter().flatten());
        for curve in curves {
            let (first, raw_last, extended_last) = match curve.keyframes.as_ref() {
                [first, .., last] => (first.time, last.time, last.time),
                [only] => (only.time, only.time, only.time + frame),
                [] => continue,
            };
            keyed = true;
            if first <= span_end && begin <= raw_last {
                last = Some(last.map_or(extended_last, |l: f64| l.max(extended_last)));
            }
        }
        keyed.then(|| {
            let zero_span = span_end <= begin;
            let end = match last {
                None => begin,
                Some(l) if zero_span => l.min(begin + frame),
                Some(l) => l.min(span_end),
            };
            Self {
                stack,
                begin,
                end,
                default_end: if zero_span { begin } else { end },
                empty: last.is_none(),
            }
        })
    }
}

/// The scene's nodes and their attributes (cameras, lights, meshes, ...).
fn node_elements(scene: &ufbx::Scene) -> HashSet<u32> {
    scene
        .nodes
        .iter()
        .flat_map(|n| {
            std::iter::once(n.element.element_id).chain(n.all_attribs.iter().map(|a| a.element_id))
        })
        .collect()
}

/// A take's time span in seconds as the importer reads it (matches the Unity 6000.0.71f1 Editor,
/// tests/projects/modelimport `smoothing.py` takes): the stack's `LocalStart` and `LocalStop`
/// (0 where missing; `ReferenceStart`/`ReferenceStop` are not used), earlier first. A span shorter
/// than [`MIN_TAKE_SPAN`] is replaced by the keys of the stack's last layer on the scene's nodes and
/// their attributes (curves of two keys or more); without such keys it stays as it is.
pub(super) fn take_span(scene: &ufbx::Scene, stack: &ufbx::AnimStack) -> (f64, f64) {
    let second = scene.metadata.ktime_second.max(1) as f64;
    let time = |name: &str| {
        stack
            .element
            .props
            .find_prop(name)
            .map_or(0.0, |p| p.value_int as f64 / second)
    };
    let (a, b) = (time("LocalStart"), time("LocalStop"));
    let span = (a.min(b), a.max(b));
    if span.1 - span.0 >= MIN_TAKE_SPAN {
        return span;
    }
    let Some(layer) = stack.layers.last() else {
        return span;
    };
    let animated = node_elements(scene);
    let mut keys = (f64::INFINITY, f64::NEG_INFINITY);
    for prop in layer.anim_props.iter() {
        if !animated.contains(&prop.element.element_id) {
            continue;
        }
        for curve in prop.anim_value.curves.iter().flatten() {
            if let [first, .., last] = curve.keyframes.as_ref() {
                keys = (keys.0.min(first.time), keys.1.max(last.time));
            }
        }
    }
    if keys.0 <= keys.1 { keys } else { span }
}

/// Spans shorter than this (single precision's epsilon, in seconds) fall back to the keys.
const MIN_TAKE_SPAN: f64 = f32::EPSILON as f64;

/// The times a clip is resampled at: its start, every frame of the take after it, and its end
/// (a range from frame 4.5 has keys at 4.5, 5, 6, ...; measured, tests/projects/modelclips).
pub(super) fn frame_times(start: f64, end: f64, fps: f64) -> Vec<f64> {
    let mut times = vec![start];
    let first = whole_frame(start, fps) + 1;
    times.extend(
        (first..)
            .map(|frame| frame as f64 / fps)
            .take_while(|&t| t < end - FRAME_EPSILON),
    );
    if end > start + FRAME_EPSILON {
        times.push(end);
    }
    times
}

/// How close a time must be to a whole frame to count as on it: in frames for a frame count
/// (`time * fps`), and the same margin in seconds where [`frame_times`] compares times.
const FRAME_EPSILON: f64 = 1e-6;

/// The last whole frame at or before `time` (a time within [`FRAME_EPSILON`] below a frame
/// counts as on it).
fn whole_frame(time: f64, fps: f64) -> i64 {
    (time * fps + FRAME_EPSILON).floor() as i64
}

/// A resampled key's time on its take, in single precision: a whole frame of the take is that
/// frame's number times one frame's length, other times (a range that starts or ends between
/// frames) the time itself. The importer reduces a clip's curves on these times and then moves
/// every key by the clip's start, `key - start` in single precision ([`super::NodeCurves::shift`],
/// [`super::curves::shift_keys`]): matches the Unity 6000.0.71f1 Editor's key times, tests/projects/modelaxis
/// Reduced at 30, 60 and 120 frames a second (three seconds at 30 give 3.0000002),
/// tests/projects/modelclips `Beyond` (frames 40 to 48 at 24 fps: its first key is 1.1920929E-07)
/// and `curvekeys.Shapes*` (frames 1 to 31 at 30 fps: 0.0333333351, 0.06666668, ...,
/// 1.00000012, and the keys Keyframe Reduction keeps at Position Errors of 101% and 102%).
/// A Humanoid clip's transform keys are measured only through its converted curves
/// (tests/projects/humanoid, humanfirstpose, modelclips `HumanLate`). Unmeasured: frame rates whose
/// single-precision frame length is below the true one (25 and 50 a second), where a clip that
/// starts on some frames gets a first key a step below 0.
pub(super) fn take_key_time(time: f64, fps: f64) -> f32 {
    let frames = time * fps;
    if (frames - frames.round()).abs() < FRAME_EPSILON {
        frames.round() as f32 * (1.0 / fps as f32)
    } else {
        time as f32
    }
}

/// A node's rotation (`x, y, z, w`, Unity's axes) in a take at `time`, with the sign ufbx
/// gives it.
fn take_rotation(
    anim: &ufbx::Anim,
    node: &ufbx::Node,
    time: f64,
    baked_axes: Option<axes::StaticAxes>,
    collapse_zero_scale: bool,
) -> [f32; 4] {
    let t = ufbx::evaluate_transform(anim, node, time);
    let q = if collapse_zero_scale && is_zero_scale(t.scale) {
        [0.0, 0.0, 0.0, 1.0]
    } else {
        unity_rotation(t.rotation)
    };
    match baked_axes {
        Some(conv) => axes::normalize_quat(conv.baked_rotation(q)),
        None => q,
    }
}

/// Whether `node` has at least one keyed `Lcl Translation`, `Lcl Rotation`, or `Lcl Scaling`
/// curve in `stack`.
pub(super) fn stack_has_trs_keys(stack: &ufbx::AnimStack, node: &ufbx::Node) -> bool {
    for layer in stack.layers.iter() {
        for prop in ["Lcl Translation", "Lcl Rotation", "Lcl Scaling"] {
            if let Some(anim_prop) = ufbx::find_anim_prop(layer, &node.element, prop)
                && anim_prop
                    .anim_value
                    .curves
                    .iter()
                    .any(|c| c.as_deref().is_some_and(|c| !c.keyframes.is_empty()))
            {
                return true;
            }
        }
    }
    false
}

/// Whether all three scale components are within 1e-6 of zero (a singular zero linear matrix).
fn is_zero_scale(s: ufbx::Vec3) -> bool {
    s.x.abs() <= 1e-6 && s.y.abs() <= 1e-6 && s.z.abs() <= 1e-6
}

/// Applies Unity 6000.0.71f1's zero-scale pivot/rotation-order conversion behavior:
/// unkeyed nodes replace near-zero rest scale components (`|s| <= 1e-6`) with `1.0`;
/// nodes with keyed TRS curves keep the unclamped scale and collapse rotation to identity
/// when all three scale components are zero (`tests/projects/modelbakeaxis`).
pub(super) fn apply_pivot_zero_scale(
    stack_keyed: bool,
    source_scale: ufbx::Vec3,
    rotation: &mut [f32; 4],
    scale: &mut [f32; 3],
) {
    if stack_keyed {
        if is_zero_scale(source_scale) {
            *rotation = [0.0, 0.0, 0.0, 1.0];
        }
    } else {
        for value in scale.iter_mut() {
            if value.abs() <= 1e-6 {
                *value = 1.0;
            }
        }
    }
}

/// A ufbx rotation in Unity's axes (the X reflection), with the sign ufbx gives it.
pub(super) fn unity_rotation(q: ufbx::Quat) -> [f32; 4] {
    [q.x as f32, -q.y as f32, -q.z as f32, q.w as f32]
}

pub(super) fn dot(a: [f32; 4], b: [f32; 4]) -> f32 {
    (0..4).map(|c| a[c] * b[c]).sum()
}

/// The signs of one node's rotations along a take, as the Editor's model importer has them:
/// the rotation at the take's start takes [`importer_sign`], and each frame after it lies in
/// the hemisphere of the frame before, so a clip that starts later in the take starts with the
/// sign the take has reached there, not with the sign its own first rotation would take.
/// Matches the Unity 6000.0.71f1 Editor, tests/projects/modelclips: `clip.Rig.Beyond`, a range
/// from frame 40 of a take whose `Spin` node has turned past half a turn by then, starts with
/// a negative w and a negative y and z, where its own matrix's sign would have them positive;
/// the clips from the take's start (`clip.HumanTwistGeneric.Scene`) start with
/// [`importer_sign`]. A turn of half a revolution or more between two frames is unmeasured,
/// as is a range that starts before its take (it takes the take's first frame's hemisphere).
#[derive(Default)]
pub(super) struct TakeSigns {
    /// Per frame of [`frame_times`] from the take's start: whether the rotation there is the
    /// negation of [`take_rotation`]'s.
    negated: Vec<bool>,
    /// The signed rotation at the last of those frames.
    last: [f32; 4],
}

impl TakeSigns {
    /// The time of frame `k` after the take's start, as [`frame_times`] has them: the start
    /// itself, then whole frames.
    fn frame_time(begin: f64, fps: f64, k: usize) -> f64 {
        if k == 0 {
            begin
        } else {
            (whole_frame(begin, fps) + k as i64) as f64 / fps
        }
    }

    /// The node's rotation at `time`, with the take's sign there. A time before the take's
    /// start takes the hemisphere of the take's first frame (unmeasured).
    pub(super) fn at(
        &mut self,
        anim: &ufbx::Anim,
        node: &ufbx::Node,
        begin: f64,
        time: f64,
        fps: f64,
        baked_axes: Option<axes::StaticAxes>,
        collapse_zero_scale: bool,
    ) -> [f32; 4] {
        let towards = |q: [f32; 4], previous: [f32; 4]| {
            if dot(q, previous) < 0.0 {
                q.map(|v| -v)
            } else {
                q
            }
        };
        if self.negated.is_empty() {
            let raw = take_rotation(anim, node, begin, baked_axes, collapse_zero_scale);
            self.last = importer_sign(raw);
            self.negated.push(self.last != raw);
        }
        // The last frame at or before `time`.
        let frame = (whole_frame(time, fps) - whole_frame(begin, fps)).max(0) as usize;
        while self.negated.len() <= frame {
            let raw = take_rotation(
                anim,
                node,
                Self::frame_time(begin, fps, self.negated.len()),
                baked_axes,
                collapse_zero_scale,
            );
            self.last = towards(raw, self.last);
            self.negated.push(self.last != raw);
        }
        let raw = take_rotation(
            anim,
            node,
            Self::frame_time(begin, fps, frame),
            baked_axes,
            collapse_zero_scale,
        );
        let signed = if self.negated[frame] {
            raw.map(|v| -v)
        } else {
            raw
        };
        towards(
            take_rotation(anim, node, time, baked_axes, collapse_zero_scale),
            signed,
        )
    }
}

/// A rotation (`x, y, z, w`) with the sign the Editor's model importer gives a node's final
/// rotation and its rotation at the start of a take: the sign a rotation matrix gives its quaternion, w
/// positive while the matrix's trace is not negative (|w| at least 1/2), else the component of the
/// largest diagonal element positive. Matches the Unity 6000.0.71f1 Editor,
/// tests/projects/modelclips `nodes.HumanTwistGeneric` and the rotation curves of
/// `clip.HumanTwistGeneric.Scene` (a Generic import: 20 node rotations and 19 curves, four of
/// each with a negative w). The Humanoid clip conversion applies the same rule to what it
/// samples (managed `HumanClipImport.ImporterSign`). Legacy imports take it too
/// (`nodes.HumanTwistLegacy`, `clip.HumanTwistLegacy.Scene`), and so do the nodes of a static
/// model whose axes are converted, after the conversion (`nodes.AxisSigned/*`, modelaxis' Signed
/// set). On a tie x decides against y or z and z against y (the root of `AxisSigned/U2S1B0H0`,
/// whose y and z elements are equal, takes z positive); a trace of exactly zero takes w positive
/// (`nodes.AxisTies/*`: the axis conversions of all 48 axis systems an FBX file can name, among
/// them half turns about the diagonals of two axes and turns of a third about the diagonals of
/// all three; recorded with the macOS Editor). The MotionQ curves of a root node keep the sign
/// of their product (unmeasured). A rotation that is zero or not a number stays as it is.
pub(super) fn importer_sign(q: [f32; 4]) -> [f32; 4] {
    let [x, y, z, w] = q;
    let (xx, yy, zz) = (x * x, y * y, z * z);
    // The diagonal of the rotation's matrix, scaled by the squared length.
    let n = xx + yy + zz + w * w;
    let (m00, m11, m22) = (
        n - 2.0 * (yy + zz),
        n - 2.0 * (xx + zz),
        n - 2.0 * (xx + yy),
    );
    let deciding = if m00 + m11 + m22 >= 0.0 {
        w
    } else if m00 >= m11 && m00 >= m22 {
        x
    } else if m11 > m22 {
        y
    } else {
        z
    };
    if deciding < 0.0 { q.map(|v| -v) } else { q }
}

/// Whether `curve`'s keyframe span overlaps `[begin, end]`.
fn curve_overlaps_span(curve: &ufbx::AnimCurve, begin: f64, end: f64) -> bool {
    match curve.keyframes.as_ref() {
        [first, .., last] => first.time <= end && begin <= last.time,
        [only] => only.time <= end && begin <= only.time,
        [] => false,
    }
}

/// Whether `prop` on `element` is animated in `stack` over `[begin, end]`.
///
/// On a single-layer stack, a property is animated only when at least one connected
/// `AnimationCurve` has keyframes overlapping `[begin, end]`: an `AnimationCurveNode` with no
/// connected curves, only 0-key curves, or keys strictly outside the take span emits no curve
/// (matches the Unity 6000.0.71f1 Editor, `tests/projects/modelanimempty`). Multi-layer stacks
/// bake layers before importing, so any `AnimationCurveNode` on any layer produces a curve.
pub(super) fn prop_animated(
    stack: &ufbx::AnimStack,
    element: &ufbx::Element,
    prop: &str,
    begin: f64,
    end: f64,
) -> bool {
    if stack.layers.len() > 1 {
        return stack
            .layers
            .iter()
            .any(|layer| ufbx::find_anim_prop(layer, element, prop).is_some());
    }
    stack.layers.first().is_some_and(|layer| {
        ufbx::find_anim_prop(layer, element, prop).is_some_and(|anim_prop| {
            anim_prop
                .anim_value
                .curves
                .iter()
                .flatten()
                .any(|curve| curve_overlaps_span(curve, begin, end))
        })
    })
}

/// Whether `node`'s `Lcl Scaling` keyframe values on `layer` all equal its rest `Lcl Scaling`
/// property (`removeConstantScaleCurves`, matches the Unity 6000.0.71f1 Editor,
/// `tests/projects/modelanimempty`: `ConstScaleNonUnitSame`, `ConstScaleNonUnitToOne`,
/// `CubicScalePulse`).
fn is_constant_rest_scale(layer: &ufbx::AnimLayer, node: &ufbx::Node) -> bool {
    let Some(anim_prop) = ufbx::find_anim_prop(layer, &node.element, "Lcl Scaling") else {
        return false;
    };
    let rest = node
        .element
        .props
        .find_prop("Lcl Scaling")
        .map_or([1.0, 1.0, 1.0], |p| {
            [p.value_vec4.x, p.value_vec4.y, p.value_vec4.z]
        });
    anim_prop
        .anim_value
        .curves
        .iter()
        .enumerate()
        .all(|(axis, curve)| {
            curve.as_deref().is_none_or(|c| {
                c.keyframes
                    .iter()
                    .all(|kf| kf.value as f32 == rest[axis] as f32)
            })
        })
}

/// Which of the node's local translation, rotation and scale the take animates (matches the Unity
/// 6000.0.71f1 Editor, `tests/projects/modeltoproot`, `modelaxis` Reduced, `modelclips`,
/// `modelanimempty`).
pub(super) fn animated_channels(
    stack: &ufbx::AnimStack,
    node: &ufbx::Node,
    begin: f64,
    end: f64,
    remove_constant_scale: bool,
) -> [bool; 3] {
    let mut channels = ["Lcl Translation", "Lcl Rotation", "Lcl Scaling"]
        .map(|prop| prop_animated(stack, &node.element, prop, begin, end));
    if channels[2]
        && remove_constant_scale
        && let [layer] = stack.layers.as_ref()
        && is_constant_rest_scale(layer, node)
    {
        channels[2] = false;
    }
    channels
}

/// Applies `ufbx`'s node adjust transform and mirror axis to a raw local translation vector.
fn adjust_translation(node: &ufbx::Node, mut v: ufbx::Vec3) -> ufbx::Vec3 {
    if node.has_adjust_transform {
        let rotated = ufbx::quat_rotate_vec3(node.adjust_pre_rotation, v);
        let scale = node.adjust_pre_scale * node.adjust_translation_scale;
        v = ufbx::Vec3 {
            x: rotated.x * scale,
            y: rotated.y * scale,
            z: rotated.z * scale,
        };
    }
    match node.adjust_mirror_axis {
        ufbx::MirrorAxis::X => v.x = -v.x,
        ufbx::MirrorAxis::Y => v.y = -v.y,
        ufbx::MirrorAxis::Z => v.z = -v.z,
        _ => {}
    }
    v
}

/// Per-node correction for non-pivoted single-layer stacks where `Lcl Translation` or
/// `Lcl Scaling` has a partial `AnimationCurveNode` whose unkeyed axes carry a `d|X/Y/Z` default
/// differing from the node's rest `Lcl` property.
///
/// On non-pivoted single-layer takes, Unity 6000.0.71f1 fills unkeyed `Lcl Translation` and
/// `Lcl Scaling` axes from the node's rest `Lcl` property rather than the curve node's channel
/// defaults (while unkeyed `Lcl Rotation` axes and pivoted nodes keep the curve node's channel
/// defaults; `tests/projects/modelanimempty` `SingleAxisConst`, `SingleAxisVary`,
/// `SingleAxisScale`, `ScalePivotPartial`).
enum TranslationFallback<'a> {
    None,
    Delta(ufbx::Vec3),
    /// Used when an unkeyed `d|X/Y/Z` default is non-finite so adding `rest - default` would
    /// produce NaN; evaluates the raw `Lcl Translation` curves directly with `rest` on unkeyed axes.
    Reevaluate {
        anim_prop: &'a ufbx::AnimProp,
        rest: [f64; 3],
    },
}

pub(super) struct SingleLayerRestFallback<'a> {
    translation: TranslationFallback<'a>,
    scale_override: [Option<f64>; 3],
}

impl<'a> SingleLayerRestFallback<'a> {
    pub(super) fn new(stack: &'a ufbx::AnimStack, node: &'a ufbx::Node, pivoted: bool) -> Self {
        let [layer] = stack.layers.as_ref() else {
            return Self {
                translation: TranslationFallback::None,
                scale_override: [None; 3],
            };
        };
        if pivoted {
            return Self {
                translation: TranslationFallback::None,
                scale_override: [None; 3],
            };
        }
        let translation = ufbx::find_anim_prop(layer, &node.element, "Lcl Translation").map_or(
            TranslationFallback::None,
            |anim_prop| {
                let rest = node
                    .element
                    .props
                    .find_prop("Lcl Translation")
                    .map_or([0.0; 3], |p| {
                        [p.value_vec4.x, p.value_vec4.y, p.value_vec4.z]
                    });
                let default = [
                    anim_prop.anim_value.default_value.x,
                    anim_prop.anim_value.default_value.y,
                    anim_prop.anim_value.default_value.z,
                ];
                let mut delta = [0.0; 3];
                let mut any = false;
                let mut non_finite = false;
                for c in 0..3 {
                    let missing = anim_prop.anim_value.curves[c]
                        .as_deref()
                        .is_none_or(|curve| curve.keyframes.is_empty());
                    if missing && default[c] != rest[c] {
                        any = true;
                        if !default[c].is_finite() {
                            non_finite = true;
                        } else {
                            delta[c] = rest[c] - default[c];
                        }
                    }
                }
                if !any {
                    TranslationFallback::None
                } else if non_finite {
                    TranslationFallback::Reevaluate { anim_prop, rest }
                } else {
                    TranslationFallback::Delta(adjust_translation(
                        node,
                        ufbx::Vec3 {
                            x: delta[0],
                            y: delta[1],
                            z: delta[2],
                        },
                    ))
                }
            },
        );

        let mut scale_override = [None; 3];
        if let Some(anim_prop) = ufbx::find_anim_prop(layer, &node.element, "Lcl Scaling") {
            let rest = node
                .element
                .props
                .find_prop("Lcl Scaling")
                .map_or([1.0; 3], |p| {
                    [p.value_vec4.x, p.value_vec4.y, p.value_vec4.z]
                });
            let default = [
                anim_prop.anim_value.default_value.x,
                anim_prop.anim_value.default_value.y,
                anim_prop.anim_value.default_value.z,
            ];
            let adj = if node.has_adjust_transform {
                node.adjust_post_scale * node.adjust_pre_scale
            } else {
                1.0
            };
            for c in 0..3 {
                let missing = anim_prop.anim_value.curves[c]
                    .as_deref()
                    .is_none_or(|curve| curve.keyframes.is_empty());
                if missing && default[c] != rest[c] {
                    scale_override[c] = Some(rest[c] * adj);
                }
            }
        }
        Self {
            translation,
            scale_override,
        }
    }

    pub(super) fn apply(&self, node: &ufbx::Node, time: f64, t: &mut ufbx::Transform) {
        match &self.translation {
            TranslationFallback::None => {}
            TranslationFallback::Delta(d) => {
                t.translation.x += d.x;
                t.translation.y += d.y;
                t.translation.z += d.z;
            }
            TranslationFallback::Reevaluate { anim_prop, rest } => {
                let mut raw = [0.0; 3];
                for c in 0..3 {
                    raw[c] = match anim_prop.anim_value.curves[c].as_deref() {
                        Some(curve) if !curve.keyframes.is_empty() => {
                            ufbx::evaluate_curve(curve, time, rest[c])
                        }
                        _ => rest[c],
                    };
                }
                t.translation = adjust_translation(
                    node,
                    ufbx::Vec3 {
                        x: raw[0],
                        y: raw[1],
                        z: raw[2],
                    },
                );
            }
        }
        if let Some(x) = self.scale_override[0] {
            t.scale.x = x;
        }
        if let Some(y) = self.scale_override[1] {
            t.scale.y = y;
        }
        if let Some(z) = self.scale_override[2] {
            t.scale.z = z;
        }
    }
}
