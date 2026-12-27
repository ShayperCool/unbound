use super::*;
use crate::effects::{Effect, EffectSpec};

#[test]
fn early_delays_scale_in_seconds_and_preserve_the_original_rate_controls() {
    for rate in [44100, 48000] {
        assert_eq!(early_offsets(rate, true), early_offsets(rate, false));
        assert_eq!(allpass_delays(rate, true), allpass_delays(rate, false));
    }
    assert_eq!(allpass_delays(32000, true), [187, 245]);
    assert_eq!(allpass_delays(96000, true), [565, 738]);
    assert_eq!(allpass_delays(22050, true), [129, 168]);
    assert_eq!(allpass_delays(1, true), [1, 1]);
    assert_eq!(
        early_offsets(96000, true),
        [[0, 762, 1928, 4876], [479, 1212, 3066, 7754]]
    );
    assert_ne!(allpass_delays(32000, true), allpass_delays(32000, false));
}

#[test]
fn initial_network_transition_matches_the_full_quad_reference_across_partial_chunks() {
    use std::collections::HashMap;
    use std::io::Read;
    for rate in [48000, 44100] {
        let file = std::fs::File::open(std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join(format!("../../tests/projects/audiopitch/Reference/unity-6000.0.71f1/wet/rate-{rate}/context_wet_quad_reverb_unwrapped.master.f32.gz"))).unwrap();
        let mut bytes = Vec::new();
        flate2::read::GzDecoder::new(file)
            .read_to_end(&mut bytes)
            .unwrap();
        let reference: Vec<_> = bytes
            .chunks_exact(4)
            .map(|x| f32::from_le_bytes(x.try_into().unwrap()))
            .collect();
        let frames = reference.len() / 4;
        let parameters: EffectSpec = serde_json::from_value(serde_json::json!({
            "id": "startup", "kind": "SFX Reverb", "effectTransitionsMeasured": true,
            "surroundEffectsMeasured": true,
            "sfx": { "dryLevel": -600.0, "room": -500.0, "roomHf": -300.0,
                "decayTime": 0.3, "decayHfRatio": 0.5, "reflections": -500.0,
                "reflectDelay": 0.007, "reverb": -500.0, "reverbDelay": 0.011,
                "diffusion": 100.0, "density": 100.0, "hfReference": 5000.0,
                "roomLf": 0.0, "lfReference": 250.0 }
        }))
        .unwrap();
        let mut effect = Effect::new(parameters, rate, 1024).unwrap();
        effect.set_layout(4);
        // The group's input starts with its ordinary one-period fade, before the effect.
        let input =
            |channel, frame| 0.0625 * (channel + 1) as f32 * (frame as f32 / 1024.0).min(1.0);
        let mut front: Vec<_> = (0..frames)
            .flat_map(|frame| [input(0, frame), input(1, frame)])
            .collect();
        let mut rear: Vec<_> = (0..frames)
            .flat_map(|frame| [input(2, frame), input(3, frame)])
            .collect();
        let mut position = 0;
        while position < frames {
            let end = (position + 97).min(frames);
            effect.process_linked(
                &mut front[position * 2..end * 2],
                &mut [&mut rear[position * 2..end * 2]],
                &mut HashMap::new(),
                &mut [],
                false,
                0,
            );
            position = end;
        }
        for (frame, expected) in reference.chunks_exact(4).enumerate() {
            let actual = [
                front[frame * 2],
                front[frame * 2 + 1],
                rear[frame * 2],
                rear[frame * 2 + 1],
            ];
            for channel in 0..4 {
                assert!(
                    (actual[channel] - expected[channel]).abs()
                        <= 2e-5 + 2e-4 * expected[channel].abs(),
                    "rate={rate} frame={frame} channel={channel}: {} != {}",
                    actual[channel],
                    expected[channel]
                );
            }
        }
    }
}

#[test]
fn room_hf_at_the_lowest_references_reaches_the_pole_limit() {
    // Unity 6000.0.71f1, tests/projects/audiodistortion live sfxreverb_hfref20/50: the
    // cosine is not limited, so very low references give the steepest allowed pole.
    for (room_hf, reference) in [(-100.0, 20.0), (-1000.0, 50.0)] {
        let mut reverb = SfxReverb::new(48000, 1024).unwrap();
        reverb.tune(&spec(&[("room_hf", room_hf), ("hf_reference", reference)]));
        assert_eq!(reverb.c.hf, 0.99, "{room_hf} {reference}");
    }
    let mut reverb = SfxReverb::new(48000, 1024).unwrap();
    reverb.tune(&spec(&[("room_hf", -1200.0), ("hf_reference", 5000.0)]));
    assert!(reverb.c.hf > 0.0 && reverb.c.hf < 0.99);
}

#[test]
fn measured_low_shelf_retains_state_while_bypassed_and_across_retuning() {
    // A nonstandard rate and partial periods exercise retained input-filter state.
    let mut reverb = SfxReverb::with_measured_response(32000, 97, true).unwrap();
    let mut parameters = spec(&[]);
    parameters.room_lf = -1800.0;
    parameters.lf_reference = 20.0;
    reverb.tune(&parameters);
    let mut input = vec![0.0625; 97 * 2];
    reverb.process(&mut input);
    let retained = reverb.lf;
    assert!(retained[..2].iter().all(|x| x.is_finite()));
    assert_ne!(retained[..2], [0.0; 2]);
    assert_eq!(retained[2..], [0.0; 2]);
    parameters.room_lf = 0.0;
    reverb.tune(&parameters);
    reverb.process(&mut vec![0.03125; 97 * 2]);
    assert_eq!(reverb.lf, retained);
    parameters.room_lf = -600.0;
    parameters.lf_reference = 317.0;
    reverb.tune(&parameters);
    assert_eq!(reverb.lf, retained);
    reverb.process(&mut vec![0.0; 97 * 2]);
    assert_ne!(reverb.lf, retained);
    assert!(reverb.lf.iter().all(|x| x.is_finite()));
    reverb.clear();
    assert_eq!(reverb.lf, [0.0; 4]);
    reverb.process(&mut vec![0.0; 97 * 2]);
    assert_eq!(reverb.lf, [0.0; 4]);
}

fn spec(overrides: &[(&str, f32)]) -> SfxReverbSpec {
    let mut p = SfxReverbSpec {
        dry_level: 0.0,
        room: -10000.0,
        room_hf: 0.0,
        decay_time: 1.0,
        decay_hf_ratio: 0.5,
        reflections: -10000.0,
        reflect_delay: 0.02,
        reverb: 0.0,
        reverb_delay: 0.04,
        diffusion: 100.0,
        density: 100.0,
        hf_reference: 5000.0,
        room_lf: 0.0,
        lf_reference: 250.0,
    };
    for (name, value) in overrides {
        let field = match *name {
            "dry" => &mut p.dry_level,
            "room" => &mut p.room,
            "reflections" => &mut p.reflections,
            "reverb" => &mut p.reverb,
            "decay" => &mut p.decay_time,
            "ratio" => &mut p.decay_hf_ratio,
            "diffusion" => &mut p.diffusion,
            "room_hf" => &mut p.room_hf,
            "hf_reference" => &mut p.hf_reference,
            _ => panic!("{name}"),
        };
        *field = *value;
    }
    p
}

/// Response to a unit left impulse at frame 0.
fn impulse(rate: u32, p: &SfxReverbSpec, frames: usize) -> Vec<f32> {
    let mut reverb = SfxReverb::new(rate, 1024).unwrap();
    reverb.tune(p);
    let mut x = vec![0.0; frames * 2];
    x[0] = 1.0;
    reverb.process(&mut x);
    x
}

fn close(a: f32, b: f32) {
    assert!((a - b).abs() <= 2e-6, "{a} != {b}");
}

#[test]
fn early_taps_match_the_native_impulse_response_at_both_rates() {
    let p = spec(&[
        ("room", 0.0),
        ("reflections", 0.0),
        ("reverb", -10000.0),
        ("dry", -10000.0),
    ]);
    // Tap gain 1/(2 sqrt 2) times the allpass chain's first sample 0.63^2.
    for (rate, left, right) in [(48000, 959, 1198), (44100, 881, 1100)] {
        let y = impulse(rate, &p, 2000);
        assert!(y[..2 * left].iter().skip(2).all(|v| v.abs() < 1e-6));
        close(y[2 * left], 0.140_325_34);
        close(y[2 * right + 1], 0.140_325_34);
    }
    // The allpass chain at 48 kHz: loops of 282 and 368 frames.
    let y = impulse(48000, &p, 2000);
    close(y[2 * (959 + 282)], -0.134_333_67);
    close(y[2 * (959 + 368)], -0.134_333_67);
}

#[test]
fn late_onset_gain_and_diffusion_split_match_native() {
    let flat = [
        ("room", 0.0),
        ("dry", -10000.0),
        ("ratio", 1.0),
        ("decay", 20.0),
    ];
    let y = impulse(
        48000,
        &spec(&[flat.as_slice(), &[("diffusion", 0.0)]].concat()),
        4000,
    );
    close(y[2 * 3847], 0.124_290_4);
    close(y[2 * 3946 + 1], 0.124_290_4);
    let y = impulse(
        48000,
        &spec(&[
            ("room", 0.0),
            ("dry", -10000.0),
            ("decay", 1.0),
            ("diffusion", 0.0),
            ("ratio", 1.0),
        ]),
        4000,
    );
    close(y[2 * 3847], 0.324_532);
    // Diffusion 100 splits each first pass into eight taps of 1/sqrt(8).
    let y = impulse(48000, &spec(&flat), 4000);
    close(y[2 * 2950], -0.043_943_3);
    close(y[2 * 2984 + 1], -0.043_943_3);
    close(y[2 * 3847], 0.043_943_3);
}

/// Native onsets (tests/projects/audioreverb and mixerreverb). A Generic zone at weight 0.8
/// scales its delays to a sum of 691.2 frames at 48 kHz.
#[test]
fn late_lines_truncate_the_delay_and_tap_sum() {
    let cases: [(u32, f32, f32, [usize; 8]); 3] = [
        (
            48000,
            0.007 * 0.8,
            0.011 * 0.8,
            [761, 1658, 1919, 2254, 2688, 3246, 3967, 4897],
        ),
        (
            48000,
            0.007,
            0.011,
            [933, 1831, 2091, 2427, 2860, 3419, 4140, 5070],
        ),
        (
            44100,
            0.0,
            0.011,
            [549, 1373, 1612, 1921, 2319, 2832, 3495, 4349],
        ),
    ];
    for (rate, reflect, delay, late) in cases {
        let mut reverb = SfxReverb::new(rate, 1024).unwrap();
        let mut p = spec(&[]);
        p.reflect_delay = reflect;
        p.reverb_delay = delay;
        reverb.tune(&p);
        assert_eq!(
            reverb.c.late.map(|tap| tap + reverb.c.fan_out[0]),
            late,
            "{rate} {reflect} {delay}"
        );
    }
}

#[test]
fn wrapped_ring_cursors_survive_multi_revolution_run_and_clear_bit_exactly() {
    for measured in [false, true] {
        let mut reverb = SfxReverb::with_measured_response(48_000, 1024, measured).unwrap();
        let mut p = spec(&[
            ("room", 0.0),
            ("reflections", -300.0),
            ("reverb", -200.0),
            ("decay", 2.5),
            ("diffusion", 85.0),
        ]);
        p.reflect_delay = 0.03;
        p.reverb_delay = 0.04;
        reverb.tune(&p);

        // Run >30,000 frames so input, early, line, and both allpass cursors wrap multiple times.
        let frames = 32_768usize;
        let mut run1 = vec![0.0f32; frames * 2];
        for i in 0..frames {
            if i % 4096 == 0 {
                run1[i * 2] = 0.5;
                run1[i * 2 + 1] = -0.25;
            }
        }
        reverb.process(&mut run1);
        assert!(run1.iter().all(|v| v.is_finite()));
        assert!(run1.iter().any(|v| v.abs() > 0.05));

        // After `clear()`, running the exact same input must reproduce bit-identical output.
        reverb.clear();
        let mut run2 = vec![0.0f32; frames * 2];
        for i in 0..frames {
            if i % 4096 == 0 {
                run2[i * 2] = 0.5;
                run2[i * 2 + 1] = -0.25;
            }
        }
        reverb.process(&mut run2);
        assert_eq!(
            run1.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
            run2.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
            "reverb clear() did not reproduce bit-exact output (measured={measured})"
        );
    }
}

#[test]
fn immediate_parameter_application_changes_a_running_early_return_without_a_ramp() {
    let mut parameters = spec(&[]);
    parameters.dry_level = -10000.0;
    parameters.room = 0.0;
    parameters.room_hf = 0.0;
    parameters.room_lf = 0.0;
    parameters.reflections = 0.0;
    parameters.reflect_delay = 0.0;
    parameters.reverb = -10000.0;
    let mut reverb = SfxReverb::new(48000, 32).unwrap();
    reverb.tune(&parameters);
    let mut before = [0.25, 0.25];
    reverb.process(&mut before);
    parameters.room = -600.0;
    reverb.tune_immediate(&parameters);
    let mut after = [0.25, 0.25];
    reverb.process(&mut after);
    let dry = 0.25 * level(parameters.dry_level);
    assert!(((after[0] - dry) / (before[0] - dry) - level(-600.0)).abs() < 1e-6);
}

#[test]
fn a_flat_room_hf_keeps_current_input_memory_for_the_next_parameter_transition() {
    let mut parameters = spec(&[]);
    parameters.room_hf = -1000.0;
    let mut reverb = SfxReverb::new(48000, 32).unwrap();
    reverb.tune(&parameters);
    reverb.process(&mut vec![0.25; 128]);
    parameters.room_hf = 0.0;
    reverb.tune(&parameters);
    reverb.process(&mut vec![0.5; 128]);
    reverb.process(&mut vec![0.125; 128]);
    assert_eq!(reverb.hf, [0.25, 0.25]);
    parameters.room_hf = -1000.0;
    reverb.tune(&parameters);
    reverb.process(&mut [0.0; 4]);
    assert_eq!(reverb.hf, [0.0, 0.0]);
}

#[test]
fn parameter_transitions_keep_histories_and_dsp_coordinates_across_device_periods() {
    for (rate, buffer) in [(48000, 1024), (32000, 256)] {
        let mut active = spec(&[("room", -1000.0), ("reflections", -2602.0)]);
        let off = spec(&[
            ("room", -10000.0),
            ("reflections", -10000.0),
            ("diffusion", 0.0),
            ("decay", 0.1),
        ]);
        let mut whole = SfxReverb::new(rate, buffer).unwrap();
        let mut split = SfxReverb::new(rate, buffer).unwrap();
        whole.tune(&active);
        split.tune(&active);
        let input: Vec<f32> = (0..buffer as usize * 16 * 2)
            .map(|i| ((i * 37 % 997) as f32 - 498.0) / 2048.0)
            .collect();
        for (block, input) in input.chunks(buffer as usize * 2).enumerate() {
            if block == 8 {
                whole.tune(&off);
                split.tune(&off);
            }
            if block == 12 {
                active.reflect_delay = 0.0;
                active.density = 23.0;
                whole.tune(&active);
                split.tune(&active);
            }
            let mut a = input.to_vec();
            let mut b = a.clone();
            whole.process(&mut a);
            for period in b.chunks_mut(74) {
                split.process(period);
            }
            assert_eq!(a, b, "{rate} {buffer} block {block}");
            if block == 9 {
                assert!(a.iter().zip(input).any(|(a, b)| (a - b).abs() > 0.0001));
            }
        }
    }
}

#[test]
fn one_surround_network_carries_rear_input_to_every_speaker_across_partial_buffers() {
    for channels in [4, 5, 6, 8] {
        // Non-probe rate and buffer also exercise the general history indexing rule.
        for (rate, buffer) in [(48000, 1024), (32000, 257)] {
            let frames = 16384;
            let mut front = vec![0.0; frames * 2];
            let mut extra = vec![vec![0.0; frames * 2]; (channels - 2_usize).div_ceil(2)];
            let channel = channels - 1;
            extra[(channel - 2) / 2][123 * 2 + channel % 2] = 0.25;
            let (mut split_front, mut split_extra) = (front.clone(), extra.clone());
            let mut whole = SfxReverb::new(rate, buffer).unwrap();
            let mut split = SfxReverb::new(rate, buffer).unwrap();
            let parameters = spec(&[("dry", -10000.0), ("room", 0.0)]);
            whole.tune(&parameters);
            split.tune(&parameters);
            whole.process_linked(
                &mut front,
                &mut extra.iter_mut().map(Vec::as_mut_slice).collect::<Vec<_>>(),
                channels,
            );
            for start in (0..frames).step_by(97) {
                let end = (start + 97).min(frames);
                let mut lanes: Vec<_> = split_extra
                    .iter_mut()
                    .map(|p| &mut p[start * 2..end * 2])
                    .collect();
                split.process_linked(&mut split_front[start * 2..end * 2], &mut lanes, channels);
            }
            assert_eq!(front, split_front);
            assert_eq!(extra, split_extra);
            for channel in 0..channels {
                let samples = if channel < 2 {
                    &front
                } else {
                    &extra[(channel - 2) / 2]
                };
                assert!(
                    samples
                        .iter()
                        .skip(channel % 2)
                        .step_by(2)
                        .any(|x| x.abs() > 1e-6),
                    "silent speaker {channel}"
                );
            }
        }
    }
}

#[test]
fn dry_level_and_wet_mixing_follow_the_measured_slot() {
    let mut reverb = SfxReverb::new(48000, 1024).unwrap();
    reverb.tune(&spec(&[("dry", -600.0)]));
    let mut x = vec![0.25, -0.125];
    reverb.process(&mut x);
    close(x[0], 0.125_296_8);
    // Wet mixing: wet * effect + (1 - wet) * input, ramped in over 64 frames.
    let json = serde_json::json!({ "id": "r", "kind": "SFX Reverb", "mixLevel": 0.5,
        "sfx": { "dryLevel": -10000.0, "room": -10000.0, "roomHf": 0.0, "decayTime": 1.0,
            "decayHfRatio": 0.5, "reflections": -10000.0, "reflectDelay": 0.02, "reverb": 0.0,
            "reverbDelay": 0.04, "diffusion": 100.0, "density": 100.0, "hfReference": 5000.0,
            "roomLf": 0.0, "lfReference": 250.0 } });
    let mut effect = Effect::new(
        serde_json::from_value::<EffectSpec>(json.clone()).unwrap(),
        48000,
        1024,
    )
    .unwrap();
    let mut x = vec![1.0f32; 2 * 128];
    effect.process(&mut x, false);
    // The effect's own dry level is -100 dB (1e-5).
    close(x[2 * 32], 32.0 / 64.0 * (0.5 * 1e-5 + 0.5));
    close(x[2 * 100], 0.5 * 1e-5 + 0.5);
    let mut lowpass: EffectSpec = serde_json::from_value(json).unwrap();
    lowpass.kind = "Lowpass".into();
    assert!(lowpass.validate(48000, 1024).is_err());
}
