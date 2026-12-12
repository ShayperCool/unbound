use super::*;

/// A committed reference capture's raw f32 samples, by path under tests/projects.
fn reference_f32(path: &str) -> Vec<f32> {
    use std::io::Read;
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/projects")
        .join(path);
    let mut bytes = Vec::new();
    flate2::read::GzDecoder::new(std::fs::File::open(path).unwrap())
        .read_to_end(&mut bytes)
        .unwrap();
    bytes
        .chunks_exact(4)
        .map(|b| f32::from_le_bytes(b.try_into().unwrap()))
        .collect()
}

/// The audiodistortion live probe's noise: one value per interleaved sample.
fn live_noise_values() -> impl Iterator<Item = f32> {
    let mut seed = 12345_u32;
    std::iter::repeat_with(move || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        ((seed >> 18) as i32 - 8192) as f32 / 32768.0
    })
}

#[test]
fn mono_chorus_matches_the_recorded_first_tap_across_partial_blocks() {
    for rate in [48000, 44100] {
        let read = |name: &str| -> Vec<f32> {
            reference_f32(&format!(
                "audiopitch/Reference/unity-6000.0.71f1/mono/rate-{rate}/context_monofx_1_{name}.master.f32.gz"
            ))
        };
        let input = read("dry_mono_clip");
        let reference = read("chorus_full");
        let spec: EffectSpec = serde_json::from_value(serde_json::json!({
            "id": "mono", "kind": "Chorus", "surroundEffectsMeasured": true,
            "slotWetMeasured": true, "slotWetTransitionsMeasured": true,
            "effectTransitionsMeasured": true, "mixLevel": 1.0,
            "chorus": { "dry": 0.2, "wet1": 0.2, "wet2": 0.5, "wet3": 0.9, "delay": 11.0, "rate": 3.0, "depth": 0.7 }
        })).unwrap();
        let mut effect = Effect::new(spec.clone(), rate, 1024).unwrap();
        effect.set_layout(1);
        let scratch = effect.scratch.as_ptr();
        for (block, samples) in input.chunks(97).enumerate() {
            let mut pair: Vec<f32> = samples.iter().flat_map(|&x| [x, x]).collect();
            effect.process(&mut pair, false);
            for (frame, values) in pair.chunks_exact(2).enumerate() {
                let expected = reference[block * 97 + frame];
                assert_eq!(values[0], values[1]);
                assert!(
                    (values[0] - expected).abs() <= 0.00002 + expected.abs() * 0.0002,
                    "{rate}/{}: {} != {expected}",
                    block * 97 + frame,
                    values[0]
                );
            }
            assert_eq!(scratch, effect.scratch.as_ptr());
        }
        // Other releases retain their existing two-lane processing until measured.
        let mut legacy = spec;
        legacy.surround_effects_measured = false;
        let mut legacy = Effect::new(legacy, rate, 1024).unwrap();
        legacy.set_layout(1);
        let mut pair: Vec<f32> = input.iter().take(4096).flat_map(|&x| [x, x]).collect();
        for block in pair.chunks_mut(1024 * 2) {
            legacy.process(block, false);
        }
        assert!(pair.chunks_exact(2).any(|v| v[0] != v[1]));
    }
}

#[test]
fn mono_static_wet_admission_is_limited_to_the_measured_profile() {
    for kind in [
        "Normalize",
        "Pitch Shifter",
        "Distortion",
        "Chorus",
        "Flange",
    ] {
        let mut spec: EffectSpec = serde_json::from_value(serde_json::json!({
            "id": "mono", "kind": kind, "surroundEffectsMeasured": true,
            "slotWetMeasured": true, "mixLevel": 0.5, "distortion": 0.7,
            "normalize": { "fade": 50.0, "lowest": 0.01, "maximum": 10.0 },
            "pitchShifter": { "pitch": 0.75 },
            "chorus": { "dry": 0.2, "wet1": 0.2, "wet2": 0.5, "wet3": 0.9, "delay": 11.0, "rate": 3.0, "depth": 0.7 },
            "flange": { "dry": 0.45, "wet": 0.55, "depth": 1.0, "rate": 0.1 }
        })).unwrap();
        for rate in [48000, 44100] {
            let config = MixerConfig {
                sample_rate: rate,
                speaker_mode: speaker_mode::MONO,
                ..Default::default()
            };
            spec.validate_in_group(&config, false).unwrap();
            spec.surround_effects_measured = false;
            assert!(spec.validate_in_group(&config, false).is_err());
            spec.surround_effects_measured = true;
            assert!(
                spec.validate_in_group(
                    &MixerConfig {
                        buffer_size: 512,
                        ..config
                    },
                    false
                )
                .is_err()
            );
        }
    }
}

#[test]
fn prologic_fallback_admission_is_limited_to_the_measured_profile() {
    for kind in ["Normalize", "Pitch Shifter", "Distortion"] {
        let mut spec: EffectSpec = serde_json::from_value(serde_json::json!({
            "id": "fallback", "kind": kind, "surroundEffectsMeasured": true,
            "slotWetMeasured": true, "mixLevel": 0.5, "distortion": 0.7,
            "normalize": { "fade": 50.0, "lowest": 0.01, "maximum": 10.0 },
            "pitchShifter": { "pitch": 0.75 }
        }))
        .unwrap();
        for rate in [48000, 44100] {
            let config = MixerConfig {
                sample_rate: rate,
                speaker_mode: speaker_mode::PROLOGIC,
                ..Default::default()
            };
            spec.validate_in_group(&config, false).unwrap();
            spec.surround_effects_measured = false;
            assert!(spec.validate_in_group(&config, false).is_err());
            spec.surround_effects_measured = true;
        }
        for (rate, buffer) in [(32000, 256), (48000, 512), (96000, 2048)] {
            let config = MixerConfig {
                sample_rate: rate,
                buffer_size: buffer,
                speaker_mode: speaker_mode::PROLOGIC,
                ..Default::default()
            };
            assert!(spec.validate_in_group(&config, false).is_err());
        }
    }
}

#[test]
fn wide_output_admission_is_limited_to_the_measured_grid() {
    for kind in ["Normalize", "Pitch Shifter"] {
        let mut spec: EffectSpec = serde_json::from_value(serde_json::json!({
            "id": "output", "kind": kind, "surroundEffectsMeasured": true,
            "slotWetMeasured": true, "mixLevel": 0.5,
            "normalize": { "fade": 50.0, "lowest": 0.01, "maximum": 10.0 },
            "pitchShifter": { "pitch": 0.75 }
        }))
        .unwrap();
        for mode in [
            speaker_mode::STEREO,
            speaker_mode::QUAD,
            speaker_mode::SURROUND,
            speaker_mode::MODE_5POINT1,
            speaker_mode::MODE_7POINT1,
        ] {
            for rate in ADDITIONAL_OUTPUT_RATES {
                for buffer in ADDITIONAL_OUTPUT_BUFFERS {
                    let config = MixerConfig {
                        sample_rate: rate,
                        buffer_size: buffer,
                        speaker_mode: mode,
                        ..Default::default()
                    };
                    if matches!((rate, buffer), (32000, 340) | (48000, 256)) {
                        assert!(spec.validate_in_group(&config, false).is_err());
                        continue;
                    }
                    spec.validate_in_group(&config, false).unwrap();
                    spec.surround_effects_measured = false;
                    let legacy_stereo = matches!(rate, 48000 | 44100)
                        && buffer == 1024
                        && mode == speaker_mode::STEREO;
                    assert_eq!(
                        spec.validate_in_group(&config, false).is_ok(),
                        legacy_stereo
                    );
                    spec.surround_effects_measured = true;
                }
            }
        }
        for (rate, buffer, mode) in [
            (22050, 512, speaker_mode::STEREO),
            (88200, 256, speaker_mode::QUAD),
            (48000, 384, speaker_mode::STEREO),
            (32000, 256, speaker_mode::MONO),
            (96000, 2048, speaker_mode::PROLOGIC),
        ] {
            let config = MixerConfig {
                sample_rate: rate,
                buffer_size: buffer,
                speaker_mode: mode,
                ..Default::default()
            };
            assert!(
                spec.validate_in_group(&config, false).is_err(),
                "{kind}: {rate}/{buffer}/{mode}"
            );
        }
    }
}

#[test]
fn send_slope_visits_active_speakers_in_order_across_partial_blocks() {
    for channels in [1, 2, 5, 8] {
        let spec: EffectSpec = serde_json::from_value(serde_json::json!({
            "id": "send", "kind": "Send", "sendTarget": "return", "sendLevel": 1.0,
            "surroundEffectsMeasured": true,
        }))
        .unwrap();
        let mut effect = Effect::new(spec.clone(), 32000, 97).unwrap();
        effect.set_layout(channels);
        let mut silent = [0.0; 97 * 2];
        let mut rear = [[0.0; 97 * 2]; MAX_EXTRA_PAIRS];
        let mut extra: Vec<&mut [f32]> = rear[..(channels - 1) / 2]
            .iter_mut()
            .map(|pair| &mut pair[..])
            .collect();
        effect.process_linked(
            &mut silent,
            &mut extra,
            &mut HashMap::new(),
            &mut [],
            false,
            97,
        );
        let mut initial = 0.0;
        for _ in 0..97 * channels {
            initial += 1.0 / (97 * channels) as f32;
        }
        let mut changed = spec;
        changed.send_level = 0.25;
        effect.update(changed, 32000, 97).unwrap();
        let mut expected = initial;
        let step = (0.25 - expected) / (97 * channels) as f32;
        for frames in [17, 31, 49] {
            let mut front = vec![1.0; frames * 2];
            let mut buffers: Vec<Vec<f32>> = (0..(channels - 1) / 2)
                .map(|_| vec![1.0; frames * 2])
                .collect();
            let mut extra: Vec<&mut [f32]> = buffers.iter_mut().map(Vec::as_mut_slice).collect();
            let mut side = HashMap::from([("return".into(), vec![0.0; frames * 2])]);
            let mut lanes: Vec<_> = (0..extra.len()).map(|_| side.clone()).collect();
            effect.process_linked(&mut front, &mut extra, &mut side, &mut lanes, false, 0);
            for frame in 0..frames {
                for channel in 0..channels {
                    let values = if channel < 2 {
                        &side["return"]
                    } else {
                        &lanes[(channel - 2) / 2]["return"]
                    };
                    assert_eq!(values[frame * 2 + channel % 2], expected);
                    expected += step;
                }
                if channels == 1 {
                    assert_eq!(side["return"][frame * 2], side["return"][frame * 2 + 1]);
                }
                if channels > 2 && channels % 2 != 0 {
                    assert_eq!(lanes.last().unwrap()["return"][frame * 2 + 1], 0.0);
                }
            }
        }
        // The following period starts from its accumulated endpoint, then corrects the error.
        let mut front = [1.0; 2];
        let mut rear = [[1.0; 2]; MAX_EXTRA_PAIRS];
        let mut extra: Vec<&mut [f32]> = rear[..(channels - 1) / 2]
            .iter_mut()
            .map(|pair| &mut pair[..])
            .collect();
        let mut side = HashMap::from([("return".into(), vec![0.0; 2])]);
        let mut lanes = vec![side.clone(); extra.len()];
        effect.process_linked(&mut front, &mut extra, &mut side, &mut lanes, false, 0);
        assert_eq!(side["return"][0], expected);
        assert!((side["return"][1] - 0.25).abs() < 0.0001);
    }
}

#[test]
fn a_newly_enabled_lowpass_matches_the_recorded_first_audible_buffer() {
    let signal: Vec<f32> = live_noise_values().take(7 * 1024 * 2).collect();
    for rate in [48000, 44100] {
        let reference = reference_f32(&format!(
            "audiodistortion/Reference/unity-6000.0.71f1/live-rate-{rate}/life_swap_source.master.f32.gz"
        ));
        let spec: EffectSpec = serde_json::from_str(
            r#"{
            "id":"lowpass", "kind":"Lowpass", "cutoff":1700.0, "resonance":1.0,
            "effectTransitionsMeasured":true
        }"#,
        )
        .unwrap();
        for period in [97, 1024] {
            let mut effect = Effect::new(spec.clone(), rate, 1024).unwrap();
            let mut actual = signal[6 * 1024 * 2..].to_vec();
            for chunk in actual.chunks_mut(period * 2) {
                effect.process(chunk, false);
            }
            for (i, value) in actual.iter().enumerate() {
                let expected = reference[6 * 1024 * 2 + i];
                assert!(
                    (value - expected).abs() <= 2e-5 + 2e-4 * expected.abs(),
                    "rate={rate} period={period} sample={i} {value} != {expected}"
                );
            }
        }
    }
}

#[test]
fn wet_transitions_survive_partial_chunks_and_repeated_descriptors() {
    for surround in [false, true] {
        for buffer in [32, 97, 1024] {
            let spec = |wet| {
                serde_json::from_value::<EffectSpec>(serde_json::json!({
                    "id": "live", "kind": "Distortion", "distortion": 0.5,
                    "mixLevel": wet, "slotWetMeasured": true, "slotWetTransitionsMeasured": true,
                    "effectTransitionsMeasured": true, "surroundEffectsMeasured": surround
                }))
                .unwrap()
            };
            let mut whole = Effect::new(spec(0.25), 44100, buffer).unwrap();
            let mut chunks = Effect::new(spec(0.25), 44100, buffer).unwrap();
            for target in [0.25, 0.5, 1.0, 0.0, 0.25] {
                whole.update(spec(target), 44100, buffer).unwrap();
                let mut a: Vec<f32> = (0..2048).map(|i| (i % 31) as f32 / 128.0 - 0.125).collect();
                let mut b = a.clone();
                for part in a.chunks_mut(buffer as usize * 2) {
                    whole.process(part, false);
                }
                for part in b.chunks_mut(14) {
                    chunks.update(spec(target), 44100, buffer).unwrap();
                    chunks.process(part, false);
                }
                assert_eq!(a, b, "wet {target}");
            }
        }
    }
}

#[test]
fn connection_period_phase_survives_long_running_effects() {
    for period in [32, 97] {
        let spec = |wet| {
            serde_json::from_value::<EffectSpec>(serde_json::json!({
                "id": "long", "kind": "Distortion", "distortion": 0.5,
                "mixLevel": wet, "slotWetMeasured": true,
                "slotWetTransitionsMeasured": true, "surroundEffectsMeasured": true
            }))
            .unwrap()
        };
        let mut young = Effect::new(spec(0.25), 48000, period).unwrap();
        let mut old = Effect::new(spec(0.25), 48000, period).unwrap();
        young.process(&mut [0.125; 256], false);
        old.process(&mut [0.125; 256], false);
        old.frames += u64::from(period) * (u64::from(u32::MAX) + 1);
        young.update(spec(0.5), 48000, period).unwrap();
        old.update(spec(0.5), 48000, period).unwrap();
        let mut a = [0.125; 256];
        let mut b = a;
        young.process(&mut a, false);
        old.process(&mut b, false);
        assert_eq!(a, b);
        assert!(a.iter().any(|sample| *sample > 0.0));
    }
}

#[test]
fn sfx_reverb_live_changes_wait_for_the_next_dsp_buffer_where_measured() {
    let spec = |dry: f32, measured: bool| {
        serde_json::from_value::<EffectSpec>(serde_json::json!({
            "id": "reverb", "kind": "SFX Reverb", "effectTransitionsMeasured": measured,
            "sfx": {
                "dryLevel": dry, "room": -10000.0, "roomHf": 0.0, "decayTime": 1.0,
                "decayHfRatio": 0.5, "reflections": -10000.0, "reflectDelay": 0.02,
                "reverb": 0.0, "reverbDelay": 0.04, "diffusion": 100.0, "density": 100.0,
                "hfReference": 5000.0, "roomLf": 0.0, "lfReference": 250.0
            }
        }))
        .unwrap()
    };
    let quieter = 10f32.powf(-600.0 / 2000.0);
    for measured in [false, true] {
        let mut effect = Effect::new(spec(0.0, measured), 48000, 1024).unwrap();
        let mut before = vec![0.25; 2 * 100];
        effect.process(&mut before, false);
        effect.update(spec(-600.0, measured), 48000, 1024).unwrap();
        // The rest of this DSP buffer, then the transition buffer.
        let mut rest = vec![0.25; 2 * (924 + 1024)];
        effect.process(&mut rest, false);
        let ratio = |frame: usize| rest[2 * frame] / before[0];
        if measured {
            // Changes wait for the next DSP buffer, where they transition (Unity
            // 6000.0.71f1, tests/projects/audiodistortion live sfxreverb_*_set).
            assert!((0..924).all(|frame| ratio(frame) == 1.0));
            assert!((ratio(924 + 1023) - quieter).abs() < 1e-6);
        } else {
            // Unmeasured profiles keep immediate application.
            assert!((ratio(0) - quieter).abs() < 1e-6);
        }
    }
}

#[test]
fn attenuation_parameter_submission_applies_across_the_whole_packet() {
    for packet in [64, 256, 480, 1024] {
        for immediate in [false, true] {
            let spec = |gain| {
                serde_json::from_value::<EffectSpec>(serde_json::json!({
                    "id": "level", "kind": "Attenuation", "gain": gain,
                    "gainImmediate": immediate
                }))
                .unwrap()
            };
            let mut effect = Effect::new(spec(1.0), 48000, 1024).unwrap();
            let mut samples = vec![1.0; packet * 2];
            effect.process(&mut samples, false);
            for gain in [0.5, 0.25, 0.0] {
                effect.update(spec(gain), 48000, 1024).unwrap();
                samples.fill(1.0);
                effect.process(&mut samples, false);
                if immediate {
                    assert!(samples.iter().all(|v| *v == gain));
                } else {
                    assert!(samples[0] > gain);
                    assert_eq!(samples[packet * 2 - 1], gain);
                }
            }
        }
    }
}

#[test]
fn interior_attenuation_carries_its_accumulated_gain_between_buffers() {
    // mixerduck/control_volume_nosend, first changing block at 48000 Hz.
    let spec = |gain| {
        serde_json::from_value::<EffectSpec>(serde_json::json!({
            "id": "level", "kind": "Attenuation", "gain": gain,
            "gainRampMeasured": true
        }))
        .unwrap()
    };
    let mut effect = Effect::new(spec(1.0), 48000, 1024).unwrap();
    effect.update(spec(0.644_302_37), 48000, 1024).unwrap();
    let mut samples = vec![1.0; 2048];
    for right in samples.iter_mut().skip(1).step_by(2) {
        *right = -0.5;
    }
    effect.process(&mut samples, false);
    assert_eq!(&samples[..4], &[1.0, -0.5, 0.999_652_6, -0.499_826_3]);
    assert_eq!(samples[2046], 0.644_634_5);
    assert_eq!(samples[2047], -0.322_317_24);
    // A different target starts from the preceding accumulated gain, including rounding.
    effect.update(spec(0.415_118_93), 48000, 1024).unwrap();
    samples.fill(1.0);
    effect.process(&mut samples, false);
    assert_eq!(samples[0], 0.644_287_1);
    assert_eq!(samples[2046], 0.415_335_2);
    // An unchanged request is held exactly on the next DSP buffer.
    samples.fill(1.0);
    effect.process(&mut samples, false);
    assert!(samples.iter().all(|gain| *gain == 0.415_118_93));
    // A different packet size and increasing gain retain the same first-frame rule.
    effect.update(spec(1.0), 44100, 256).unwrap();
    let mut shorter = vec![1.0; 512];
    effect.process(&mut shorter, false);
    assert_eq!(shorter[0], 0.415_118_93);
    assert!(shorter[510] > shorter[0] && shorter[510] < 1.0);
}

#[test]
fn measured_attenuation_ramp_is_independent_of_render_chunk_boundaries() {
    let spec = |gain| {
        serde_json::from_value::<EffectSpec>(serde_json::json!({
            "id": "level", "kind": "Attenuation", "gain": gain,
            "gainRampMeasured": true
        }))
        .unwrap()
    };
    for bypass in [false, true] {
        let render = |chunks: &[usize]| {
            let mut effect = Effect::new(spec(1.0), 48000, 1024).unwrap();
            effect.update(spec(0.644_302_37), 48000, 1024).unwrap();
            let mut output = vec![1.0; 4096];
            let mut offset = 0;
            for &frames in chunks {
                effect.process(&mut output[offset..offset + frames * 2], bypass);
                offset += frames * 2;
            }
            assert_eq!(offset, output.len());
            output
        };
        let whole = render(&[1024, 1024]);
        assert_eq!(render(&[256; 8]), whole);
        assert_eq!(render(&[63, 1, 192, 256, 512, 480, 480, 64]), whole);
        assert_eq!(whole[2048], 0.644_302_37);
    }
}

#[test]
fn live_send_gain_changes_ramp_without_resetting_or_muting_the_dry_signal() {
    for rate in [48000, 44100] {
        let spec = |level| {
            serde_json::from_value::<EffectSpec>(serde_json::json!({
                "id": "send", "kind": "Send", "sendTarget": "receive", "sendLevel": level
            }))
            .unwrap()
        };
        let mut effect = Effect::new(spec(0.25), rate, 32).unwrap();
        let mut sidechains = HashMap::from([("receive".to_string(), vec![0.0; 32])]);
        let mut dry = vec![1.0; 32];
        effect.process_routed(&mut dry, &mut sidechains, 0);
        assert_eq!(sidechains["receive"], vec![0.25; 32]);
        for (from, to) in [(0.25, 0.75), (0.75, 0.125)] {
            for chunk in 0..3 {
                // Equal descriptors are submitted repeatedly, including midway through a ramp.
                effect.update(spec(to), rate, 32).unwrap();
                sidechains.get_mut("receive").unwrap().fill(0.0);
                effect.process_routed(&mut dry, &mut sidechains, 0);
                for frame in 0..16 {
                    for channel in 0..2 {
                        let position = ((chunk * 16 + frame) * 2 + channel).min(64);
                        let expected = from + (to - from) * position as f32 / 64.0;
                        assert_eq!(sidechains["receive"][frame * 2 + channel], expected);
                    }
                }
                assert_eq!(dry, vec![1.0; 32]);
            }
        }
        effect.reset();
        sidechains.get_mut("receive").unwrap().fill(0.0);
        effect.process_routed(&mut dry, &mut sidechains, 0);
        assert_eq!(sidechains["receive"], vec![0.125; 32]);
    }
}

#[test]
fn the_kind_table_round_trips_and_keeps_the_former_kind_lists() {
    for (kind, name, _) in EffectKind::NAMES {
        assert_eq!(EffectKind::parse(name), Some(kind));
        assert_eq!(kind.name(), name);
    }
    assert_eq!(EffectKind::parse("Unmeasured Effect"), None);
    let names = |rule: fn(EffectKind) -> bool| -> Vec<&str> {
        EffectKind::NAMES
            .iter()
            .filter(|(kind, _, _)| rule(*kind))
            .map(|(_, name, _)| *name)
            .collect()
    };
    assert_eq!(
        names(EffectKind::bypass_keeps_state),
        [
            "Compressor",
            "ParamEQ",
            "Lowpass Simple",
            "Highpass Simple",
            "Distortion",
            "Chorus",
            "Flange",
            "Normalize",
            "Pitch Shifter"
        ]
    );
    assert_eq!(
        names(EffectKind::fades_in_when_bypassed),
        [
            "Echo",
            "SFX Reverb",
            "Duck Volume",
            "Compressor",
            "ParamEQ",
            "Lowpass Simple",
            "Highpass Simple",
            "Distortion",
            "Chorus",
            "Flange",
            "Normalize",
            "Pitch Shifter"
        ]
    );
    assert_eq!(
        names(EffectKind::fades_in_when_active),
        ["Lowpass", "Highpass"]
    );
    assert_eq!(
        names(EffectKind::layout_limited),
        ["Normalize", "Pitch Shifter"]
    );
}

#[test]
fn kernels_without_parameters_leave_the_samples_instead_of_panicking() {
    // validate_in_group rejects these when active; the audio thread must not panic anyway.
    for kind in [
        "Distortion",
        "Chorus",
        "Flange",
        "Normalize",
        "Pitch Shifter",
        "Compressor",
        "Duck Volume",
    ] {
        let spec: EffectSpec =
            serde_json::from_value(serde_json::json!({ "id": "e", "kind": kind })).unwrap();
        let mut effect = Effect::new(spec, 48000, 1024).unwrap();
        let mut samples = [0.25_f32, -0.5, 0.125, 0.0];
        effect.process(&mut samples, false);
        effect.process_routed(&mut samples, &mut HashMap::new(), 0);
        assert_eq!(samples, [0.25, -0.5, 0.125, 0.0], "{kind}");
    }
}

#[test]
fn slot_wet_blends_independent_dry_and_processed_signals_without_growing_scratch() {
    for rate in [48000, 44100] {
        for (kind, parameters) in [
            ("Distortion", serde_json::json!({ "distortion": 0.5 })),
            (
                "Chorus",
                serde_json::json!({ "chorus": { "dry": 0.5, "wet1": 0.5, "wet2": 0.5, "delay": 40.0, "rate": 0.8, "depth": 0.03 } }),
            ),
            (
                "Flange",
                serde_json::json!({ "flange": { "dry": 0.45, "wet": 0.55, "depth": 1.0, "rate": 0.1 } }),
            ),
            (
                "Normalize",
                serde_json::json!({ "normalize": { "fade": 5000.0, "lowest": 0.1, "maximum": 20.0 } }),
            ),
            (
                "Pitch Shifter",
                serde_json::json!({ "pitchShifter": { "pitch": 0.75 } }),
            ),
        ] {
            for level in [0.0, 0.25, 0.5, 1.0, 2.5, 31.674294] {
                let mut json = parameters.clone();
                json["id"] = "wet".into();
                json["kind"] = kind.into();
                let dry_spec: EffectSpec = serde_json::from_value(json).unwrap();
                let mut wet_spec = dry_spec.clone();
                wet_spec.mix_level = Some(level);
                wet_spec.slot_wet_measured = true;
                wet_spec
                    .validate_in_group(&MixerConfig::default(), false)
                    .unwrap();
                let mut processed = Effect::new(dry_spec, rate, 1024).unwrap();
                let mut wet = Effect::new(wet_spec, rate, 1024).unwrap();
                let allocation = wet.scratch.as_ptr();
                let capacity = wet.scratch.capacity();
                let mut frame = 0;
                // Irregular chunks verify the fade is a continuous frame clock.
                for frames in [17, 31, 256, 1024, 1024] {
                    let input: Vec<f32> = (0..frames * 2)
                        .map(|i| ((i * 17 % 127) as f32 - 63.0) / 128.0)
                        .collect();
                    let mut expected = input.clone();
                    let mut actual = input.clone();
                    processed.process(&mut expected, false);
                    wet.process(&mut actual, false);
                    for i in 0..actual.len() {
                        let ramp = ((frame + i / 2) as f32 / 64.0).min(1.0);
                        assert_eq!(
                            actual[i],
                            if level == 0.0 {
                                input[i]
                            } else {
                                (level * expected[i] + (1.0 - level).max(-1.0) * input[i]) * ramp
                            },
                            "{kind}, {level}, {frame}, {i}"
                        );
                    }
                    assert_eq!(allocation, wet.scratch.as_ptr());
                    assert_eq!(capacity, wet.scratch.capacity());
                    frame += frames;
                }
                let mut bypass = [0.25, -0.5];
                wet.process(&mut bypass, true);
                assert_eq!(bypass, [0.25, -0.5]);
            }
        }
    }
}

#[test]
fn distortion_matches_native_dc_and_large_bipolar_samples() {
    let mut x = [0.0, 0.00001, -0.000005, 0.5, -0.25, 4.0, -2.0];
    distortion(&mut x, 0.5);
    let native = [
        0.0,
        0.000029999399,
        -0.0000149998496,
        0.75,
        -0.5,
        1.3333334,
        -1.2,
    ];
    for (actual, expected) in x.into_iter().zip(native) {
        assert!((actual - expected).abs() < 1e-7);
    }
    let mut endpoint = [0.06451613, -0.032258064];
    distortion(&mut endpoint, 1.0);
    assert!((endpoint[0] - 0.9992754).abs() < 1e-7);
    assert!((endpoint[1] + 0.99850196).abs() < 1e-7);
    let mut dry = [0.5, -2.0];
    distortion(&mut dry, 0.0);
    assert_eq!(dry, [0.5, -2.0]);
}

#[test]
fn simple_filter_coefficients_follow_the_measured_two_segment_curve() {
    // Native impulse responses (tests/projects/mixercompressor): first sample a^2.
    for (cutoff, rate, expected) in [
        (5000.0, 48000, 0.3955872),
        (14000.0, 44100, 0.6660725),
        (17000.0, 48000, 0.7520257),
        (21999.0, 44100, 0.9999582),
    ] {
        assert!(
            (SimpleFilter::coefficient(cutoff, rate) - expected).abs() < 2e-7,
            "{cutoff} {rate}"
        );
    }
    assert_eq!(SimpleFilter::coefficient(22000.0, 48000), 1.0);
    let mut high = SimpleFilter::default();
    let mut x = [0.5_f32, -0.5, 0.0, 0.0];
    high.process(&mut x, true, 22000.0, 44100);
    assert_eq!(x, [0.0; 4]);
}

#[test]
fn param_eq_boosts_its_center_by_the_squared_gain_and_passes_dc() {
    let mut eq = ParamEq::default();
    eq.tune(
        &ParamEqSpec {
            center: 1000.0,
            octaves: 1.0,
            gain: 3.0,
        },
        48000,
    );
    // Native's first impulse sample for this setting (eq_boost).
    assert!((eq.b[0] - 1.1703296).abs() < 1e-6);
    let dc: f64 = eq.b.iter().sum::<f64>() / (1.0 + eq.a[0] + eq.a[1]);
    assert!((dc - 1.0).abs() < 1e-12);
    // |H(e^jw0)| = gain^2 at the center.
    let w = 2.0 * std::f64::consts::PI * 1000.0 / 48000.0;
    let response = |c: [f64; 3]| {
        let re: f64 = (0..3).map(|i| c[i] * (i as f64 * w).cos()).sum();
        let im: f64 = (0..3).map(|i| -c[i] * (i as f64 * w).sin()).sum();
        re.hypot(im)
    };
    let gain = response(eq.b) / response([1.0, eq.a[0], eq.a[1]]);
    assert!((gain - 9.0).abs() < 1e-9);
}

fn echo_spec(delay: f32, dry: f32, wet: f32, decay: f32, measured: bool) -> EffectSpec {
    serde_json::from_value(serde_json::json!({
        "id": "echo", "kind": "Echo", "delay": delay, "decay": decay,
        "dryMix": dry, "wetMix": wet, "effectTransitionsMeasured": measured,
    }))
    .unwrap()
}

/// The live probe's input: one silent buffer, then the noise, per channel.
fn live_noise(channels: usize, blocks: usize) -> Vec<f32> {
    live_noise_values()
        .take(blocks * 1024 * channels)
        .enumerate()
        .map(|(i, value)| if i < 1024 * channels { 0.0 } else { value })
        .collect()
}

fn live_master(case: &str, rate: u32) -> Vec<f32> {
    reference_f32(&format!(
        "audiodistortion/Reference/unity-6000.0.71f1/live-rate-{rate}/{case}.master.f32.gz"
    ))
}

#[test]
fn echo_delay_changes_match_the_recorded_master_bit_for_bit() {
    // (case, initial, changed, dry, wet, decay, schedule of (buffer, delay or None for
    // a wet-mix submission)). Component delays arrive truncated to whole milliseconds.
    type Step = (usize, Option<f32>);
    let main = |changed: f32| -> Vec<Step> {
        vec![
            (6, Some(changed)),
            (12, Some(37.0)),
            (13, Some(changed)),
            (18, Some(37.0)),
        ]
    };
    let cases: [(&str, f32, f32, f32, f32, Vec<Step>); 9] = [
        ("life_echo_delay_down", 0.4, 0.7, 0.6, 11.0, main(11.0)),
        ("life_echo_delay_up", 0.4, 0.7, 0.6, 300.0, main(300.0)),
        ("life_echo_delay_edge", 0.4, 0.7, 0.6, 498.0, main(498.0)),
        ("life_echo_delay_beyond", 0.4, 0.7, 0.6, 800.0, main(800.0)),
        ("life_echo_delay_round", 0.4, 0.7, 0.6, 20.0, main(20.0)),
        ("echo_delay_set", 1.0, 1.0, 0.0, 11.0, main(11.0)),
        ("echo_delay_set_beyond", 1.0, 1.0, 0.0, 800.0, main(800.0)),
        ("echo_delay_round", 1.0, 1.0, 0.0, 20.52, main(20.52)),
        (
            "life_echo_delay_pending",
            0.4,
            0.7,
            0.6,
            11.0,
            vec![(6, Some(11.0)), (7, Some(37.0)), (12, None)],
        ),
    ];
    let input = live_noise(2, 24);
    for rate in [48000, 44100] {
        for (case, dry, wet, decay, _, schedule) in &cases {
            let mut spec = echo_spec(37.0, *dry, *wet, *decay, true);
            let mut effect = Effect::new(spec.clone(), rate, 1024).unwrap();
            let mut output = input.clone();
            for (block, samples) in output.chunks_mut(2048).enumerate() {
                for (_, step) in schedule.iter().filter(|(at, _)| *at == block) {
                    match step {
                        Some(delay) => spec.delay = *delay,
                        None => spec.wet_mix = 0.5,
                    }
                    effect.update(spec.clone(), rate, 1024).unwrap();
                }
                effect.process(samples, false);
            }
            let reference = live_master(case, rate);
            let first = output
                .iter()
                .zip(&reference)
                .position(|(a, b)| a.to_bits() != b.to_bits());
            assert_eq!(first, None, "{case} at {rate} Hz");
        }
    }
}

#[test]
fn echo_delay_frames_round_and_rings_keep_headroom() {
    assert_eq!(Echo::frames(20.52, 48000).unwrap(), 992);
    assert_eq!(Echo::frames(20.52, 44100).unwrap(), 912);
    assert_eq!(Echo::frames(37.0, 44100).unwrap(), 1632);
    // Half-second multiples at least 128 frames beyond the delay, in whole eight frames.
    assert_eq!(Echo::capacity(1776, 48000), 24000);
    assert_eq!(Echo::capacity(23872, 48000), 24000);
    assert_eq!(Echo::capacity(23880, 48000), 48000);
    assert_eq!(Echo::capacity(1632, 44100), 22056);
    assert_eq!(Echo::capacity(21968, 44100), 44104);
    for delay in [1.0, 11.0, 498.0, 5000.0] {
        for rate in [8000, 44100, 48000, 96000] {
            let frames = Echo::frames(delay, rate).unwrap();
            assert!(Echo::capacity(frames, rate) >= frames + ECHO_HEADROOM_FRAMES);
        }
    }
    assert_eq!(Echo::quantize(-1.000_01), i16::MIN);
    assert_eq!(Echo::quantize(-1.0), -32767);
    assert_eq!(Echo::quantize(1.5), i16::MAX);
    assert_eq!(Echo::quantize(f32::NAN), 0);
}

#[test]
fn a_delay_submitted_during_the_crossfade_waits_for_the_next_submission() {
    let mut echo = Echo::default();
    echo.tune(37.0, 48000, true).unwrap();
    echo.tune(11.0, 48000, true).unwrap();
    assert_eq!(echo.crossfade, ECHO_CROSSFADE_FRAMES);
    echo.tune(300.0, 48000, true).unwrap();
    assert_eq!((echo.delay, echo.frames), (11.0, 528));
    // A waiting delay beyond the ring reserves its memory without growing the ring yet.
    echo.tune(800.0, 48000, true).unwrap();
    assert_eq!((echo.delay, echo.history.len()), (11.0, 24000));
    assert!(echo.history.capacity() >= 48000);
    let spec = echo_spec(300.0, 1.0, 1.0, 0.0, true);
    echo.process(&mut [0.0; 2 * 2048], &spec);
    assert_eq!(echo.crossfade, 0);
    // Processing alone does not apply it; the next submission does.
    assert_eq!(echo.delay, 11.0);
    echo.tune(300.0, 48000, true).unwrap();
    assert_eq!((echo.delay, echo.frames), (300.0, 14400));
    assert_eq!(echo.crossfade, ECHO_CROSSFADE_FRAMES);
    // An equal frame count moves no tap and needs no crossfade.
    let mut echo = Echo::default();
    echo.tune(37.0, 48000, true).unwrap();
    echo.tune(37.01, 48000, true).unwrap();
    assert_eq!(echo.crossfade, 0);
}

#[test]
fn only_an_echo_parameter_submission_applies_a_waiting_delay() {
    let mut spec = echo_spec(37.0, 0.4, 0.7, 0.6, true);
    let mut effect = Effect::new(spec.clone(), 48000, 1024).unwrap();
    spec.delay = 11.0;
    effect.update(spec.clone(), 48000, 1024).unwrap();
    spec.delay = 300.0;
    effect.update(spec.clone(), 48000, 1024).unwrap();
    effect.process(&mut [0.0; 2 * 2048], false);
    assert_eq!(effect.echo.crossfade, 0);
    // A resubmitted group with a new slot wet level is no Echo submission.
    spec.mix_level = Some(0.5);
    effect.update(spec.clone(), 48000, 1024).unwrap();
    assert_eq!(effect.echo.delay, 11.0);
    spec.wet_mix = 0.5;
    effect.update(spec.clone(), 48000, 1024).unwrap();
    assert_eq!((effect.echo.delay, effect.echo.frames), (300.0, 14400));
}

#[test]
fn fresh_units_take_the_submitted_delay_and_lanes_follow_the_applied_one() {
    let mut spec = echo_spec(37.0, 0.4, 0.7, 0.6, true);
    let mut effect = Effect::new(spec.clone(), 48000, 1024).unwrap();
    spec.delay = 800.0;
    effect.update(spec.clone(), 48000, 1024).unwrap();
    spec.delay = 11.0;
    effect.update(spec.clone(), 48000, 1024).unwrap();
    assert_eq!(
        (effect.echo.delay, effect.echo.history.len()),
        (800.0, 48000)
    );
    // A lane made now applies the same delay and takes the waiting one with the front.
    let mut lane = effect.mirror(48000, 1024).unwrap();
    assert_eq!((lane.echo.delay, lane.spec.delay), (800.0, 11.0));
    effect.process(&mut [0.0; 2 * 2048], false);
    lane.process(&mut [0.0; 2 * 2048], false);
    spec.wet_mix = 0.5;
    for unit in [&mut effect, &mut lane] {
        unit.update(spec.clone(), 48000, 1024).unwrap();
        assert_eq!(unit.echo.delay, 11.0);
    }
    // Reconnection keeps the ring; a fresh unit has the ring Effect::new makes, in the
    // same memory.
    effect.restart();
    assert_eq!(effect.echo.history.len(), 48000);
    let memory = effect.echo.history.as_ptr();
    effect.reset();
    assert_eq!(effect.echo.history.as_ptr(), memory);
    let new = Effect::new(spec.clone(), 48000, 1024).unwrap();
    assert_eq!(
        (
            effect.echo.delay,
            effect.echo.frames,
            effect.echo.history.len()
        ),
        (new.echo.delay, new.echo.frames, new.echo.history.len())
    );
    assert_eq!(
        (effect.echo.read, effect.echo.write),
        (new.echo.read, new.echo.write)
    );
    // A delay still waiting at a reset is the one the fresh unit uses; its larger ring was
    // reserved when it was submitted.
    spec.delay = 37.0;
    effect.update(spec.clone(), 48000, 1024).unwrap();
    spec.delay = 800.0;
    effect.update(spec.clone(), 48000, 1024).unwrap();
    assert_eq!(
        (effect.echo.delay, effect.echo.history.len()),
        (37.0, 24000)
    );
    let memory = effect.echo.history.as_ptr();
    effect.reset();
    assert_eq!(effect.echo.history.as_ptr(), memory);
    assert_eq!((effect.echo.delay, effect.echo.crossfade), (800.0, 0));
    assert_eq!(effect.echo.history.len(), 48000);
    // A lane made during a crossfade lets a delay wait there too.
    spec.delay = 37.0;
    effect.update(spec.clone(), 48000, 1024).unwrap();
    let lane = effect.mirror(48000, 1024).unwrap();
    assert_eq!(lane.echo.crossfade, effect.echo.crossfade);
    // A delay still waiting when the lane is made is reserved there too, so a reset takes
    // it on every pair without allocating.
    spec.delay = 800.0;
    effect.update(spec.clone(), 48000, 1024).unwrap();
    let mut lane = effect.mirror(48000, 1024).unwrap();
    assert_eq!((lane.echo.delay, lane.spec.delay), (37.0, 800.0));
    let memory = lane.echo.history.as_ptr();
    assert!(lane.echo.history.capacity() >= 48000);
    lane.reset();
    effect.reset();
    assert_eq!(lane.echo.history.as_ptr(), memory);
    assert_eq!((lane.echo.delay, effect.echo.delay), (800.0, 800.0));
}

#[test]
fn unmeasured_releases_restart_the_echo_history_on_a_delay_change() {
    let spec = echo_spec(37.0, 0.0, 1.0, 0.0, false);
    let mut echo = Echo::default();
    echo.tune(37.0, 48000, false).unwrap();
    let mut impulse = vec![0.0; 2 * 1024];
    impulse[0] = 0.5;
    echo.process(&mut impulse, &spec);
    echo.tune(11.0, 48000, false).unwrap();
    assert_eq!(echo.crossfade, 0);
    let mut tail = vec![0.0; 2 * 4096];
    echo.process(&mut tail, &spec);
    assert!(tail.iter().all(|x| *x == 0.0));
    // The measured rule keeps the impulse, now heard through the crossfade.
    let mut echo = Echo::default();
    echo.tune(37.0, 48000, true).unwrap();
    let mut impulse = vec![0.0; 2 * 1024];
    impulse[0] = 0.5;
    echo.process(&mut impulse, &spec);
    echo.tune(11.0, 48000, true).unwrap();
    let mut tail = vec![0.0; 2 * 4096];
    echo.process(&mut tail, &spec);
    assert!(tail.iter().any(|x| *x != 0.0));
}

#[test]
fn a_reset_echo_keeps_its_delay_and_ring() {
    let mut echo = Echo::default();
    echo.tune(37.0, 44100, true).unwrap();
    echo.tune(11.0, 44100, true).unwrap();
    let spec = echo_spec(11.0, 1.0, 1.0, 0.5, true);
    echo.process(&mut [0.25; 2 * 512], &spec);
    echo.reset();
    assert_eq!((echo.read, echo.write, echo.crossfade), (0, echo.frames, 0));
    assert_eq!((echo.history.len(), echo.frames), (22056, 488));
    assert!(echo.history.iter().all(|h| *h == [0; 2]));
}
