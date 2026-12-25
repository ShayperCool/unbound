use super::{
    AdditiveReference, AnimatedUserProperty, ClipEvent, ClipMask, ClipSettings, CurveKey,
    FloatCurve, Key, ModelClip, NodeCurves, ParameterCurve, curves, descriptions,
    hierarchy::{Builder, quat_mul, rotate},
    settings::{animation_compression_off, motion_node_name},
    take::{
        SingleLayerRestFallback, Take, TakeSigns, animated_channels, apply_pivot_zero_scale, dot,
        frame_times, prop_animated, stack_has_trs_keys, take_key_time, unity_rotation,
    },
};
use crate::meta::{FileIdAllocator, FileIdSource, boolean, class, float, int};
use std::collections::HashMap;
use unbound_yaml::Value;

impl<'a> Builder<'a> {
    /// The clips: those the meta's `clipAnimations` define (ranges of takes), or one per take;
    /// then the Editor's hidden `__preview__<take>` clip of every take.
    /// The model's clips, and warnings about content they do not reproduce.
    pub(super) fn clips(
        &self,
        scene: &ufbx::Scene,
        imp: &Value,
        ids: &mut FileIdAllocator,
        animated_user_properties: &[AnimatedUserProperty],
    ) -> (Vec<ModelClip>, Vec<String>) {
        let fps = if scene.settings.frames_per_second > 0.0 {
            scene.settings.frames_per_second
        } else {
            30.0
        };
        let takes: Vec<Take> = scene
            .anim_stacks
            .iter()
            .filter_map(|s| Take::new(scene, s))
            .collect();
        let mut ranges = clip_ranges(imp);
        // Without clips in the meta, each take makes one of its default clip range (`begin..default_end`,
        // matching Unity 6000.0.71f1 where a take whose LocalStart == LocalStop yields a 0-frame default clip).
        let take_clips = ranges.is_empty();
        if take_clips {
            for take in &takes {
                let name = take.stack.element.name.to_string();
                ranges.push(ClipRange::take(
                    &name,
                    take.begin * fps,
                    take.default_end * fps,
                ));
            }
        }
        // IDs the meta gives clips (`internalID`) are taken first, so a hashed ID never collides.
        for range in &ranges {
            if let Some(id) = range.internal_id {
                ids.reserve(id);
            }
        }
        let previews: Vec<(String, i64)> = takes
            .iter()
            .map(|Take { stack, .. }| {
                let name = format!("__preview__{}", stack.element.name);
                let (id, _) = self.asset_id(ids, class::ANIMATION_CLIP, "AnimationClip", &name);
                (stack.element.name.to_string(), id)
            })
            .collect();
        // Blend channel element → the renderers' paths and the shape's name it drives.
        let mut shape_channels: HashMap<u32, Vec<(String, String)>> = HashMap::new();
        for (index, node) in self.sources.iter().enumerate() {
            let Some(mesh) = node.mesh.as_ref() else {
                continue;
            };
            for channel in self.blend_channels(mesh) {
                shape_channels
                    .entry(channel.element.element_id)
                    .or_default()
                    .push((self.path_of(index as u32), channel.element.name.to_string()));
            }
        }
        // Compression Off keeps a key on every frame from the clip's first one, with smooth
        // tangents; the reducing modes reduce those keys (measured: tests/projects/modelclips,
        // modelaxis Reduced).
        let every_frame = animation_compression_off(imp);
        // Humanoid clips become muscle curves converted from these transform curves; the
        // Editor reduces the muscle curves, not the transforms, so they keep every frame here
        // and the conversion reduces its curves (`ModelClip::human_key_reduction`).
        let human = self.settings.animation_type == 3;
        let reduction = (!every_frame && !human).then(|| Reduction::read(imp, fps));
        let human_key_reduction =
            (!every_frame && human).then(|| Reduction::read(imp, fps).position);
        // The root node of a generic avatar (`motionNodeName`): its motion relative to the model's
        // root becomes the clips' MotionT/MotionQ curves on the Animator, which root motion uses
        // (measured, tests/projects/modelroot). Without an avatar there is none. Humanoid clips
        // move the root through their body curves; a root node there is not supported.
        let motion_node = motion_node_name(imp)
            .filter(|name| !name.is_empty() && self.settings.avatar_setup != 0)
            .filter(|name| {
                let generic = self.settings.animation_type == 2;
                if !generic && self.settings.animation_type == 3 {
                    tracing::warn!("{}: the root node '{name}' of a Humanoid model is ignored (not supported)", self.name);
                }
                generic
            })
            .and_then(|name| {
                let found = (1..self.model.nodes.len() as u32)
                    .find(|&i| self.path_of(i) == name)
                    .or_else(|| (1..self.model.nodes.len() as u32).find(|&i| self.model.nodes[i as usize].name == name));
                if found.is_none() {
                    tracing::warn!("{}: the root node '{name}' is not in the model; its clips have no motion curves", self.name);
                }
                found
            });
        let mut clips = Vec::new();
        let mut warnings = Vec::new();
        // Per take and node, the signs of its rotations along the take.
        let mut take_signs: HashMap<(u32, u32), TakeSigns> = HashMap::new();
        // Per take, cached whole-take transform curves and per-node animated channel bitmasks
        // shared by partial-take humanoid clips cut from the same take.
        let mut whole_take_human: HashMap<u32, (Vec<NodeCurves>, Vec<(String, u8)>)> =
            HashMap::new();
        let preview_ranges = takes.iter().map(|take| {
            let name = take.stack.element.name.to_string();
            let mut range = ClipRange::take(&name, take.begin * fps, take.end * fps);
            range.name = format!("__preview__{name}");
            range.preview = true;
            range
        });
        for range in ranges.into_iter().chain(preview_ranges.collect::<Vec<_>>()) {
            let take = takes
                .iter()
                .find(|t| t.stack.element.name.to_string() == range.take)
                .or_else(|| takes.first());
            let Some(&Take {
                stack,
                begin: time_begin,
                end: time_end,
                empty,
                ..
            }) = take
            else {
                continue;
            };
            // A clip whose range has no frames (its last frame is its first — whether from
            // `clipAnimations` or from a take whose LocalStart == LocalStop) imports as an empty
            // clip, whatever the rig, with the Editor's warning (matches Unity 6000.0.71f1,
            // tests/projects/modelclips HumanSingle, GenericSingle, LegacySingle: no curves,
            // length 1; its events, parameter curves and root node motion curves are unmeasured).
            // A range ending before it starts is unmeasured and taken the same way.
            let no_frames = !range.preview && !(take_clips && empty) && range.last <= range.first;
            if no_frames && range.last == range.first {
                warnings.push(format!(
                    "Model '{}' contains animation clip '{}' which has length of 0 frames (start={}, end={}). It will result in empty animation.",
                    self.name, range.name, range.first as f32, range.last as f32
                ));
            } else if no_frames {
                warnings.push(format!(
                    "clip '{}' ends before it starts (first frame {}, last frame {}): imported as an empty clip (not measured)",
                    range.name, range.first, range.last
                ));
            }
            let empty = empty || no_frames;
            let opts = ufbx::BakeOpts {
                resample_rate: fps,
                minimum_sample_rate: fps,
                key_reduction_enabled: true,
                ..Default::default()
            };
            let Ok(baked) = ufbx::bake_anim(scene, &stack.anim, opts) else {
                continue;
            };
            // A range past the take's end ends with the take (its last key inside the span).
            let start = range.first / fps;
            let end = (range.last.max(range.first) / fps).min(time_end.max(start));
            let clip_start_f32 = (range.first as f32) / (fps as f32);
            let clip_end_f32 = (range.last as f32) / (fps as f32);
            let is_partial_human = human
                && !range.preview
                && !empty
                && ((clip_start_f32 - time_begin as f32).abs() > 1e-4
                    || (clip_end_f32 - time_end as f32).abs() > 1e-4);
            // Humanoid clips are converted to muscle curves from the take's transform curves (the
            // full take is converted and then sliced to `[clip_start_f32, clip_end_f32]` when the
            // clip covers only part of its take), with masked body parts dropped and extra
            // transform curves kept according to the clip's mask.
            if self.settings.animation_type == 3 && !range.preview && !empty {
                // The body parts are the meta's `bodyMask`, whatever the mask type (see
                // ModelClip::human_parts_off); an asset mask's transform list is read where the
                // model's documents are made, which warns when it turns transforms off.
                if matches!(&range.mask, ClipMask::Paths(paths) if paths.is_empty()) {
                    warnings.push(format!(
                        "humanoid clip '{}' has a mask made from the model without transforms: the transform curves it keeps are not measured (every animated transform keeps its curves)",
                        range.name
                    ));
                }
            }
            let mut human_transforms = human.then(Vec::new);
            let mut human_transform_channels = Vec::new();
            let mut curves = Vec::new();
            if is_partial_human {
                let (take_curves, take_channels) = whole_take_human
                    .entry(stack.element.element_id)
                    .or_insert_with(|| {
                        let mut take_curves = Vec::new();
                        let mut take_channels = Vec::new();
                        for node in baked.nodes.iter() {
                            let Some(&index) = self.node_index.get(&node.element_id) else {
                                continue;
                            };
                            let path = self.path_of(index);
                            let source = self.sources[index as usize];
                            let pivoted = self.pivoted(index);
                            let animated = animated_channels(
                                stack,
                                source,
                                time_begin,
                                time_end,
                                self.settings.remove_constant_scale_curves && !pivoted,
                            );
                            let extra = if pivoted && animated != [false; 3] {
                                [true; 3]
                            } else {
                                animated
                            };
                            if extra != [false; 3] {
                                let mask = (extra[0] as u8)
                                    | ((extra[1] as u8) << 1)
                                    | ((extra[2] as u8) << 2);
                                take_channels.push((path.clone(), mask));
                            }
                            take_curves.push(self.sample_node_curves(
                                stack,
                                index,
                                path,
                                pivoted,
                                [true; 3],
                                time_begin,
                                time_begin,
                                time_end,
                                fps,
                                None,
                                &mut take_signs,
                            ));
                        }
                        take_curves.sort_by(|a, b| a.path.cmp(&b.path));
                        (take_curves, take_channels)
                    });
                curves = take_curves.clone();
                if let Some(kept) = &mut human_transforms {
                    for (path, mask) in take_channels.iter() {
                        if range.mask != ClipMask::None && range.mask.keeps(path) {
                            kept.push(path.clone());
                            human_transform_channels.push((path.clone(), *mask));
                        }
                    }
                }
            } else {
                for node in baked.nodes.iter().filter(|_| !empty) {
                    let Some(&index) = self.node_index.get(&node.element_id) else {
                        continue;
                    };
                    let path = self.path_of(index);
                    // A Humanoid clip's mask does not take a node out of the conversion: it says
                    // which other transforms keep their curves.
                    if !human && !range.mask.keeps(&path) {
                        continue;
                    }
                    // Every animated translation, rotation and scale gets its curves, constant ones
                    // too (measured with every animation compression, unless `removeConstantScaleCurves`
                    // drops a constant rest-scale curve); a node whose take has no keyed curves
                    // overlapping the take span (including empty or 0-key AnimationCurveNodes) gets
                    // none (tests/projects/modeltoproot, modelaxis Reduced, modelanimempty). Pivoted
                    // nodes with at least one animated channel keep all three channels because their
                    // position follows rotation and scale. Humanoid clips keep all three channels in
                    // `curves` for muscle conversion and record per-path animated channel masks in
                    // `human_transform_channels` so non-humanoid extra bones keep only animated ones.
                    let source = self.sources[index as usize];
                    let pivoted = self.pivoted(index);
                    let animated = animated_channels(
                        stack,
                        source,
                        time_begin,
                        time_end,
                        self.settings.remove_constant_scale_curves && !pivoted,
                    );
                    let channels = if human || (pivoted && animated != [false; 3]) {
                        [true; 3]
                    } else {
                        animated
                    };
                    if channels == [false; 3] {
                        continue;
                    }
                    if let Some(kept) = &mut human_transforms {
                        let extra = if pivoted && animated != [false; 3] {
                            [true; 3]
                        } else {
                            animated
                        };
                        if extra != [false; 3]
                            && range.mask != ClipMask::None
                            && range.mask.keeps(&path)
                        {
                            kept.push(path.clone());
                            let mask = (extra[0] as u8)
                                | ((extra[1] as u8) << 1)
                                | ((extra[2] as u8) << 2);
                            human_transform_channels.push((path.clone(), mask));
                        }
                    }
                    curves.push(self.sample_node_curves(
                        stack,
                        index,
                        path,
                        pivoted,
                        channels,
                        time_begin,
                        start,
                        end,
                        fps,
                        reduction.as_ref(),
                        &mut take_signs,
                    ));
                }
                curves.sort_by(|a, b| a.path.cmp(&b.path));
            }
            // Blend shape weights: the channels' DeformPercent, on their meshes' renderers.
            let mut floats = Vec::new();
            for element in baked.elements.iter().filter(|_| !empty) {
                let Some(targets) = shape_channels.get(&element.element_id) else {
                    continue;
                };
                for prop in element.props.iter() {
                    if prop.name.to_string() != "DeformPercent" {
                        continue;
                    }
                    let source = &scene.elements[element.element_id as usize];
                    if !prop_animated(stack, source, "DeformPercent", time_begin, time_end) {
                        continue;
                    }
                    let keys: Vec<Key<1>> = frame_times(start, end, fps)
                        .into_iter()
                        .map(|time| Key {
                            time: take_key_time(time, fps),
                            value: [ufbx::evaluate_prop_flags(
                                &stack.anim,
                                source,
                                "DeformPercent",
                                time,
                                0,
                            )
                            .value_vec4
                            .x as f32],
                        })
                        .collect();
                    // Smooth slopes on every frame, as with Compression Off, before the keys
                    // are reduced and moved to the clip's times (tests/projects/modelclips
                    // `curvekeys.Shapes*`).
                    let (mut keys, slopes) = match &reduction {
                        None => {
                            let slopes = curves::key_slopes(&keys, true);
                            (keys, slopes)
                        }
                        Some(reduction) => reduction.float(&keys),
                    };
                    curves::shift_keys(&mut keys, start as f32);
                    for (path, name) in targets {
                        floats.push(FloatCurve {
                            path: path.clone(),
                            attribute: format!("blendShape.{name}"),
                            class_id: class::SKINNED_MESH_RENDERER,
                            keys: keys.clone(),
                            slopes: slopes.clone(),
                        });
                    }
                }
            }
            let file_id = match (range.preview, range.internal_id) {
                (true, _) => previews
                    .iter()
                    .find(|(take, _)| *take == range.take)
                    .map(|(_, id)| (*id, FileIdSource::Derived)),
                (false, Some(id)) => Some((id, FileIdSource::Meta)),
                (false, None) => None,
            }
            .unwrap_or_else(|| {
                self.asset_id(ids, class::ANIMATION_CLIP, "AnimationClip", &range.name)
            });
            // In single precision, as the Editor's clip length (a range from frame 40 to 48 at
            // 24 fps is 0.33333337 s). A Generic or Humanoid clip ends at the clip time of its last
            // frame: 31 frames at 30 a second are 1.0333334 s, one step past the range's 1.0333333
            // (tests/projects/modelclips HumanLong), and frames 1 to 31 of a take are 1.00000012 s
            // (`ShapesOff`); a Legacy clip at its range's span, its end less its start rounded
            // once to single precision (tests/projects/modelaxis Reduced: Drift, 3 s; modelclips
            // ends.LegacyEvents117: frames 1 to 17 at 30 a second, 0.533333361, one step past
            // the difference of the ends each in single precision). A Humanoid clip ends at its last key after its conversion into
            // muscle curves (managed `HumanClip`: `HumanLate` is 0.99999994 s long, its last
            // muscle key). A clip without keys has the range (0, 1) of an empty AnimationClip.
            let length = if empty {
                1.0
            } else if self.settings.animation_type == 1 {
                (end - start) as f32
            } else {
                take_key_time(end, fps) - start as f32
            };
            let additive_reference = match range.additive_frame {
                Some(frame) if range.has_additive_reference => {
                    let inside = frame >= range.first && frame <= range.last;
                    AdditiveReference {
                        enabled: true,
                        clip: if inside {
                            Some(file_id.0)
                        } else {
                            previews
                                .iter()
                                .find(|(take, _)| *take == stack.element.name.to_string())
                                .map(|(_, id)| *id)
                        },
                        time: if inside {
                            ((frame - range.first) / fps) as f32
                        } else {
                            (frame / fps - time_begin) as f32
                        },
                    }
                }
                // Without a reference pose the frame is kept as a time on the take.
                frame => AdditiveReference {
                    enabled: false,
                    clip: None,
                    time: frame.map_or(0.0, |f| (f / fps) as f32),
                },
            };
            if let Some(node) = motion_node.filter(|_| !no_frames) {
                floats.extend(self.motion_curves(node, stack, start, end, fps));
            }
            // Event and parameter curve times are normalized to the range's span, its end less
            // its start (frames 1 to 31 at 30 a second: 1, where the last rotation key is at
            // 1.00000012 and a Humanoid clip's last muscle key at 0.99999994;
            // tests/projects/modelclips events.HumanLateEvents, ends.HumanLateCurve,
            // events.GenericLateCurve), and a Generic or Humanoid clip ends at its last key or
            // event, whichever is later (a Humanoid clip's keys are its converted curves': managed
            // `HumanClip`). A Legacy clip's length is its span; a range of no frames keeps them on
            // its length of 1. A Legacy model clip has no events, whatever its settings list
            // (modelclips events.LegacyEvents117).
            let legacy = self.settings.animation_type == 1;
            let span = if empty || legacy {
                length
            } else {
                (end - start) as f32
            };
            let length = if empty || legacy {
                length
            } else {
                let events = range.events.iter().map(|e| e.time * span);
                let keys = range
                    .parameters
                    .iter()
                    .filter_map(|c| c.keys.last().map(|k| k.time * span));
                events.chain(keys).fold(length, f32::max)
            };
            let mut parameters: Vec<ParameterCurve> = range
                .parameters
                .iter()
                .map(|c| ParameterCurve {
                    keys: c
                        .keys
                        .iter()
                        .map(|k| CurveKey {
                            time: k.time * span,
                            in_slope: if span > 0.0 { k.in_slope / span } else { 0.0 },
                            out_slope: if span > 0.0 { k.out_slope / span } else { 0.0 },
                            ..*k
                        })
                        .collect(),
                    ..c.clone()
                })
                .collect();
            if !range.preview && !empty && !animated_user_properties.is_empty() {
                let take_name = stack.element.name.as_ref();
                let rel_start = (start - time_begin).max(0.0) as f32;
                let rel_end = (end - time_begin).max(rel_start as f64) as f32;
                for ap in animated_user_properties {
                    if ap.take != take_name {
                        continue;
                    }
                    let keys = descriptions::slice_curve_keys(&ap.keys, rel_start, rel_end);
                    if !keys.is_empty() {
                        parameters.push(ParameterCurve {
                            name: ap.name.clone(),
                            keys,
                            pre_infinity: 2,
                            post_infinity: 2,
                        });
                    }
                }
            }
            clips.push(ModelClip {
                file_id: file_id.into(),
                name: range.name,
                legacy,
                sample_rate: fps as f32,
                take_start: if is_partial_human {
                    time_begin as f32
                } else {
                    start as f32
                },
                length,
                wrap_mode: range.wrap_mode,
                loop_time: range.loop_time,
                loop_blend: range.loop_blend,
                cycle_offset: range.cycle_offset,
                curves,
                floats,
                events: range
                    .events
                    .iter()
                    .filter(|_| !legacy)
                    .map(|e| ClipEvent {
                        time: e.time * span,
                        ..e.clone()
                    })
                    .collect(),
                parameters,
                mask: range.mask.clone(),
                // A Humanoid clip's transform curves keep every frame under every compression.
                smooth: every_frame || human,
                human_key_reduction,
                human_transforms,
                human_transform_channels,
                human_parts_off: if human { range.body_parts_off } else { 0 },
                human_clip_range: is_partial_human.then_some((clip_start_f32, clip_end_f32)),
                additive_reference,
                settings: range.settings.clone(),
                preview: range.preview,
            });
        }
        (clips, warnings)
    }

    /// Samples one node's transform curves over `[start, end]` on `stack`, aligning quaternion
    /// hemisphere with `take_signs`, applying optional keyframe reduction, and shifting by `start`.
    #[allow(clippy::too_many_arguments)]
    fn sample_node_curves(
        &self,
        stack: &ufbx::AnimStack,
        index: u32,
        path: String,
        pivoted: bool,
        channels: [bool; 3],
        time_begin: f64,
        start: f64,
        end: f64,
        fps: f64,
        reduction: Option<&Reduction>,
        take_signs: &mut HashMap<(u32, u32), TakeSigns>,
    ) -> NodeCurves {
        let source = self.sources[index as usize];
        let fallback = SingleLayerRestFallback::new(stack, source, pivoted);
        let converts_pivots = !self.obj && self.node_converts_pivots(source);
        let stack_keyed = converts_pivots && stack_has_trs_keys(stack, source);
        // Every frame of the range; a pivoted node's position follows its rotation and scale too,
        // so it is evaluated as placed.
        let times = frame_times(start, end, fps);
        let mut positions = Vec::with_capacity(if channels[0] { times.len() } else { 0 });
        let mut rotations = Vec::with_capacity(if channels[1] { times.len() } else { 0 });
        let mut scales = Vec::with_capacity(if channels[2] { times.len() } else { 0 });
        for time in times {
            let mut t = ufbx::evaluate_transform(&stack.anim, source, time);
            fallback.apply(source, time, &mut t);
            let mut raw_rotation = unity_rotation(t.rotation);
            let mut raw_scale = [t.scale.x as f32, t.scale.y as f32, t.scale.z as f32];
            if converts_pivots {
                apply_pivot_zero_scale(stack_keyed, t.scale, &mut raw_rotation, &mut raw_scale);
            }
            // On the take's times until the curves are made (see `take_key_time`). One rule for
            // every rig type. A Humanoid clip's transform keys feed the muscle conversion, whose
            // own sample times follow the same single-precision frame arithmetic
            // (tests/projects/humanfirstpose, modelclips HumanReduced).
            let frame_time = take_key_time(time, fps);
            if channels[0] {
                // Positions end exactly at the range's end, rotations and scales on its last
                // frame's time (tests/projects/modelaxis Reduced: Drift, positions;
                // tests/projects/modelclips ends.HumanTwistLate: frames 1 to 31 of a take at 30 a
                // second, whose kept positions end at 0.99999994 and rotations and scales at
                // 1.00000012).
                let position_time = if time == end { end as f32 } else { frame_time };
                positions.push(Key {
                    time: position_time,
                    value: self.baked_position(self.position(self.placed(index, &t))),
                });
            }
            if channels[1] {
                rotations.push(Key {
                    time: frame_time,
                    value: self.baked_rotation(raw_rotation),
                });
            }
            if channels[2] {
                scales.push(Key {
                    time: frame_time,
                    value: self.baked_scale(raw_scale),
                });
            }
        }
        // The first key takes the sign the take's rotations have there and the others keep theirs
        // towards it (the track then puts each in the previous one's hemisphere).
        if let Some(first) = rotations.first().map(|key| key.value) {
            let signed = take_signs
                .entry((stack.element.element_id, index))
                .or_default()
                .at(
                    &stack.anim,
                    source,
                    time_begin,
                    start,
                    fps,
                    self.baked_axes,
                    stack_keyed,
                );
            if dot(first, signed) < 0.0 {
                for key in &mut rotations {
                    key.value = key.value.map(|v| -v);
                }
            }
        }
        let mut node = match reduction {
            None => NodeCurves::new(path, positions, rotations, scales),
            Some(reduction) => reduction.node(path, &positions, &rotations, &scales),
        };
        node.shift(start as f32);
        node
    }

    /// The MotionT (position) and MotionQ (rotation) curves of a root node: its pose relative to
    /// the model's root, at the clip's frames.
    fn motion_curves(
        &self,
        node: u32,
        stack: &ufbx::AnimStack,
        start: f64,
        end: f64,
        fps: f64,
    ) -> Vec<FloatCurve> {
        let mut chain = Vec::new();
        let mut at = Some(node);
        while let Some(i) = at {
            if self.model.nodes[i as usize].parent.is_none() {
                break;
            }
            chain.push(i);
            at = self.model.nodes[i as usize].parent;
        }
        chain.reverse();
        let chain_pivot_state: Vec<(bool, bool)> = chain
            .iter()
            .map(|&i| {
                let src = self.sources[i as usize];
                let converts = !self.obj && self.node_converts_pivots(src);
                (converts, converts && stack_has_trs_keys(stack, src))
            })
            .collect();
        let mut position: [Vec<Key<1>>; 3] = Default::default();
        let mut rotation: [Vec<Key<1>>; 4] = Default::default();
        let mut last: Option<[f32; 4]> = None;
        for time in frame_times(start, end, fps) {
            let (mut p, mut q, mut s) = ([0f32; 3], [0f32, 0.0, 0.0, 1.0], [1f32; 3]);
            for (&i, &(converts, keyed)) in chain.iter().zip(&chain_pivot_state) {
                let t = ufbx::evaluate_transform(&stack.anim, self.sources[i as usize], time);
                let mut raw_rot = unity_rotation(t.rotation);
                let mut raw_scale = [t.scale.x as f32, t.scale.y as f32, t.scale.z as f32];
                if converts {
                    apply_pivot_zero_scale(keyed, t.scale, &mut raw_rot, &mut raw_scale);
                }
                let lp = self.baked_position(self.position(self.placed(i, &t)));
                let lq = self.baked_rotation(raw_rot);
                let ls = self.baked_scale(raw_scale);
                let moved = rotate(q, [lp[0] * s[0], lp[1] * s[1], lp[2] * s[2]]);
                p = [p[0] + moved[0], p[1] + moved[1], p[2] + moved[2]];
                q = quat_mul(q, lq);
                s = [s[0] * ls[0], s[1] * ls[1], s[2] * ls[2]];
            }
            // In one hemisphere from key to key.
            if last.is_some_and(|l| (0..4).map(|c| l[c] * q[c]).sum::<f32>() < 0.0) {
                q = q.map(|v| -v);
            }
            last = Some(q);
            let time = (time - start) as f32;
            for c in 0..3 {
                position[c].push(Key {
                    time,
                    value: [p[c]],
                });
            }
            for c in 0..4 {
                rotation[c].push(Key {
                    time,
                    value: [q[c]],
                });
            }
        }
        let curve = |attribute: String, keys: Vec<Key<1>>| FloatCurve {
            path: String::new(),
            attribute,
            class_id: class::ANIMATOR,
            slopes: curves::key_slopes(&keys, true),
            keys,
        };
        let [px, py, pz] = position;
        let [qx, qy, qz, qw] = rotation;
        vec![
            curve("MotionT.x".into(), px),
            curve("MotionT.y".into(), py),
            curve("MotionT.z".into(), pz),
            curve("MotionQ.x".into(), qx),
            curve("MotionQ.y".into(), qy),
            curve("MotionQ.z".into(), qz),
            curve("MotionQ.w".into(), qw),
        ]
    }
}

/// One entry of the meta's `clipAnimations`, or a whole take.
pub(super) struct ClipRange {
    pub(super) name: String,
    pub(super) take: String,
    pub(super) internal_id: Option<i64>,
    /// Frames on the take's timeline.
    pub(super) first: f64,
    pub(super) last: f64,
    pub(super) wrap_mode: i32,
    pub(super) loop_time: bool,
    pub(super) loop_blend: bool,
    pub(super) cycle_offset: f32,
    pub(super) has_additive_reference: bool,
    pub(super) additive_frame: Option<f64>,
    /// Times normalized to the clip's length, as the importer stores them.
    pub(super) events: Vec<ClipEvent>,
    /// Times normalized to the clip's length.
    pub(super) parameters: Vec<ParameterCurve>,
    pub(super) mask: ClipMask,
    /// The parts of the humanoid body `bodyMask` turns off (see [`ModelClip::human_parts_off`]).
    pub(super) body_parts_off: u16,
    pub(super) settings: ClipSettings,
    pub(super) preview: bool,
}

impl ClipRange {
    pub(super) fn take(name: &str, first: f64, last: f64) -> Self {
        Self {
            name: name.to_string(),
            take: name.to_string(),
            internal_id: None,
            first,
            last,
            wrap_mode: 0,
            loop_time: false,
            loop_blend: false,
            cycle_offset: 0.0,
            has_additive_reference: false,
            additive_frame: None,
            events: Vec::new(),
            parameters: Vec::new(),
            mask: ClipMask::None,
            body_parts_off: 0,
            settings: ClipSettings::default(),
            preview: false,
        }
    }

    pub(super) fn read(item: &Value) -> Self {
        let name = item
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let flag = |key: &str, default: bool| boolean(item, key).unwrap_or(default);
        let defaults = ClipSettings::default();
        let mask = match int(item, "maskType").unwrap_or(3) {
            0 => ClipMask::Paths(
                item.get("transformMask")
                    .and_then(Value::as_seq)
                    .unwrap_or_default()
                    .iter()
                    .map(|e| {
                        (
                            e.get("path")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_string(),
                            float(e, "weight").unwrap_or(1.0),
                        )
                    })
                    .collect(),
            ),
            1 => {
                let source = item.get("maskSource");
                let guid = source.and_then(|s| s.get("guid")).and_then(Value::as_str);
                match guid {
                    Some(guid) => ClipMask::Asset {
                        guid: guid.to_string(),
                        file_id: source.and_then(|s| int(s, "fileID")).unwrap_or(0),
                    },
                    None => ClipMask::None,
                }
            }
            _ => ClipMask::None,
        };
        Self {
            take: item
                .get("takeName")
                .and_then(Value::as_str)
                .map_or_else(|| name.clone(), str::to_string),
            internal_id: int(item, "internalID").filter(|&id| id != 0),
            first: float(item, "firstFrame").unwrap_or(0.0) as f64,
            last: float(item, "lastFrame").unwrap_or(0.0) as f64,
            wrap_mode: int(item, "wrapMode").unwrap_or(0) as i32,
            loop_time: flag("loopTime", false),
            loop_blend: flag("loopBlend", false),
            cycle_offset: float(item, "cycleOffset").unwrap_or(0.0),
            has_additive_reference: flag("hasAdditiveReferencePose", false),
            additive_frame: float(item, "additiveReferencePoseFrame").map(f64::from),
            events: item
                .get("events")
                .and_then(Value::as_seq)
                .unwrap_or_default()
                .iter()
                .map(|e| ClipEvent {
                    time: float(e, "time").unwrap_or(0.0),
                    function_name: e
                        .get("functionName")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                    data: e
                        .get("data")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                    float_parameter: float(e, "floatParameter").unwrap_or(0.0),
                    int_parameter: int(e, "intParameter").unwrap_or(0) as i32,
                    message_options: int(e, "messageOptions").unwrap_or(0) as i32,
                })
                .collect(),
            parameters: item
                .get("curves")
                .and_then(Value::as_seq)
                .unwrap_or_default()
                .iter()
                .map(|c| {
                    let curve = c.get("curve");
                    let keys = curve
                        .and_then(|v| v.get("curve"))
                        .and_then(Value::as_seq)
                        .unwrap_or_default();
                    ParameterCurve {
                        name: c
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string(),
                        keys: keys
                            .iter()
                            .map(|k| CurveKey {
                                time: float(k, "time").unwrap_or(0.0),
                                value: float(k, "value").unwrap_or(0.0),
                                in_slope: float(k, "inSlope").unwrap_or(0.0),
                                out_slope: float(k, "outSlope").unwrap_or(0.0),
                                tangent_mode: int(k, "tangentMode").unwrap_or(0) as i32,
                                weighted_mode: int(k, "weightedMode").unwrap_or(0) as i32,
                                in_weight: float(k, "inWeight").unwrap_or(1.0 / 3.0),
                                out_weight: float(k, "outWeight").unwrap_or(1.0 / 3.0),
                            })
                            .collect(),
                        pre_infinity: curve.and_then(|v| int(v, "preInfinity")).unwrap_or(2) as i32,
                        post_infinity: curve.and_then(|v| int(v, "postInfinity")).unwrap_or(2)
                            as i32,
                    }
                })
                .collect(),
            mask,
            body_parts_off: body_parts_off(item.get("bodyMask").and_then(Value::as_str)),
            settings: ClipSettings {
                mirror: flag("mirror", defaults.mirror),
                orientation_offset_y: float(item, "orientationOffsetY").unwrap_or(0.0),
                level: float(item, "level").unwrap_or(0.0),
                loop_blend_orientation: flag("loopBlendOrientation", false),
                loop_blend_position_y: flag("loopBlendPositionY", false),
                loop_blend_position_xz: flag("loopBlendPositionXZ", false),
                keep_original_orientation: flag("keepOriginalOrientation", false),
                keep_original_position_y: flag("keepOriginalPositionY", true),
                keep_original_position_xz: flag("keepOriginalPositionXZ", false),
                height_from_feet: flag("heightFromFeet", false),
            },
            name,
            preview: false,
        }
    }
}

/// The parts of the humanoid body a clip's `bodyMask` turns off, one bit per part (see
/// [`ModelClip::human_parts_off`]): the meta's string of thirteen 32-bit values, one per part,
/// low byte first, a part off when its value is zero. A missing or malformed mask turns none off.
pub(super) fn body_parts_off(mask: Option<&str>) -> u16 {
    /// The parts of the humanoid body (AvatarMaskBodyPart.LastBodyPart).
    const PARTS: usize = 13;
    let Some(mask) = mask.filter(|m| m.len() % 8 == 0 && m.bytes().all(|b| b.is_ascii_hexdigit()))
    else {
        return 0;
    };
    mask.as_bytes()
        .chunks(8)
        .take(PARTS)
        .enumerate()
        .filter(|(_, part)| part.iter().all(|&digit| digit == b'0'))
        .fold(0, |off, (i, _)| off | 1 << i)
}

pub(super) fn clip_ranges(imp: &Value) -> Vec<ClipRange> {
    imp.path("animations.clipAnimations")
        .and_then(Value::as_seq)
        .unwrap_or_default()
        .iter()
        .map(ClipRange::read)
        .collect()
}

/// The keyframe reduction of the reducing animation compressions (Keyframe Reduction, Keyframe
/// Reduction and Compression, Optimal): the meta's errors applied to every-frame curves by
/// [`curves::reduce`], positions with linear and rotations, scales and floats with smooth
/// slopes (measured: tests/projects/modelaxis Reduced, tests/projects/blendshapes clip).
struct Reduction {
    /// One frame, seconds.
    step: f32,
    /// Degrees.
    rotation: f32,
    /// Fractions (the meta's percentages / 100); float curves take the position error.
    position: f32,
    scale: f32,
}

/// `ModelImporterAnimationCompression.KeyframeReductionAndCompression`.
pub(super) const ANIMATION_COMPRESSION_REDUCTION_AND_COMPRESSION: i64 = 2;

impl Reduction {
    /// The meta's errors default to 0.5 (degrees, percent).
    fn read(imp: &Value, fps: f64) -> Self {
        let error = |key| float(imp, key).unwrap_or(0.5) as f32;
        Self {
            step: 1.0 / fps as f32,
            rotation: error("animations.animationRotationError"),
            position: error("animations.animationPositionError") / 100.0,
            scale: error("animations.animationScaleError") / 100.0,
        }
    }

    fn node(
        &self,
        path: String,
        positions: &[Key<3>],
        rotations: &[Key<4>],
        scales: &[Key<3>],
    ) -> NodeCurves {
        let (positions, position_slopes) = curves::reduce(
            positions,
            &curves::key_slopes(positions, false),
            self.step,
            curves::vector_within(self.position),
        );
        let rotations = curves::continuous_rotations(rotations);
        let (rotations, rotation_slopes) = curves::reduce(
            &rotations,
            &curves::key_slopes(&rotations, true),
            self.step,
            curves::rotation_within(self.rotation),
        );
        let (scales, scale_slopes) = curves::reduce(
            scales,
            &curves::key_slopes(scales, true),
            self.step,
            curves::vector_within(self.scale),
        );
        NodeCurves {
            path,
            positions,
            rotations,
            scales,
            position_slopes,
            rotation_slopes,
            scale_slopes,
        }
    }

    fn float(&self, keys: &[Key<1>]) -> (Vec<Key<1>>, curves::Slopes<1>) {
        curves::reduce(
            keys,
            &curves::key_slopes(keys, true),
            self.step,
            curves::float_within(self.position),
        )
    }
}
