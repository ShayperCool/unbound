use super::*;
use crate::protocol::AudioSourceCommand;

#[test]
fn unmeasured_multichannel_voices_are_refused_with_a_diagnostic_code() {
    for (mode, blend, channels, stream) in [
        (speaker_mode::PROLOGIC, 0.5, 6, false),
        (speaker_mode::PROLOGIC, 1.0, 4, true),
        (speaker_mode::STEREO, 0.0, 9, false),
        (speaker_mode::QUAD, 1.0, 12, true),
        (speaker_mode::MODE_7POINT1, 0.0, 16, false),
    ] {
        for kind in [command::PLAY, command::PLAY_ONE_SHOT] {
            let mut mixer = Mixer::new(MixerConfig {
                speaker_mode: mode,
                ..Default::default()
            });
            mixer.output_rules.multichannel_voices = true;
            let mut frame = vec![0.0; channels];
            frame[2] = 0.25;
            let mut clip = Clip::new(channels, 48000, frame.repeat(1024));
            clip.stream = stream;
            mixer.add_clip(1, clip);
            source_with(&mut mixer, 7, 1, |params| params.spatial_blend = blend);
            let command = AudioSourceCommand {
                kind,
                clip: 1,
                volume_scale: 1.0,
                ..Default::default()
            };
            assert_eq!(
                mixer.command_error(7, &command),
                INPUT_UNSUPPORTED,
                "{mode} {channels}"
            );
            assert!(!mixer.command(7, &command));
            assert_eq!(mixer.source_state(7).main, voice_state::NONE);
            assert_eq!(mixer.source_state(7).one_shots, 0);
            // Ordinary inputs remain usable in these layouts and source contexts.
            mixer.add_clip(2, Clip::new(2, 48000, [0.125, 0.25].repeat(1024)));
            source_with(&mut mixer, 7, 2, |params| params.spatial_blend = blend);
            let ordinary = AudioSourceCommand {
                kind,
                clip: 2,
                volume_scale: 1.0,
                ..Default::default()
            };
            assert_eq!(mixer.command_error(7, &ordinary), 0);
            assert!(mixer.command(7, &ordinary));
            let channels = mixer.config.output_channels();
            let mut output = vec![0.0; 97 * channels];
            mixer.render(&mut output, channels);
            assert!(output.iter().any(|value| *value != 0.0));
        }
    }
}

#[test]
fn an_unmeasured_live_context_stops_only_the_six_input_voices() {
    let mut mixer = Mixer::new(MixerConfig {
        speaker_mode: speaker_mode::PROLOGIC,
        ..Default::default()
    });
    mixer.output_rules.multichannel_voices = true;
    mixer.add_clip(
        1,
        Clip::new(6, 48000, [0.0, 0.0, 0.25, 0.0, 0.0, 0.0].repeat(1024)),
    );
    mixer.add_clip(2, Clip::new(2, 48000, [0.125, 0.25].repeat(1024)));
    source_with(&mut mixer, 7, 1, |_| {});
    play(&mut mixer, 7, command::PLAY, 0.0);
    assert!(mixer.command(
        7,
        &AudioSourceCommand {
            kind: command::PLAY_ONE_SHOT,
            clip: 2,
            volume_scale: 1.0,
            ..Default::default()
        }
    ));
    assert!(mixer.command(
        7,
        &AudioSourceCommand {
            kind: command::PLAY_ONE_SHOT,
            clip: 1,
            volume_scale: 1.0,
            ..Default::default()
        }
    ));
    let params = SourceParams {
        clip: 1,
        spatial_blend: 1.0,
        ..Default::default()
    };
    assert_eq!(mixer.update_source(7, params.clone()), INPUT_UNSUPPORTED);
    assert_eq!(mixer.source_state(7).main, voice_state::NONE);
    assert_eq!(mixer.source_state(7).one_shots, 1);
    assert_eq!(mixer.update_source(7, params), 0);
    let mut output = [0.0; 97 * 2];
    mixer.render(&mut output, 2);
    assert!(output.iter().any(|value| *value != 0.0));
}

#[test]
fn render_side_six_input_rejection_is_reported_on_the_next_control_update() {
    let mut mixer = Mixer::new(MixerConfig::default());
    mixer.output_rules.multichannel_voices = true;
    mixer.add_clip(
        1,
        Clip::new(6, 48000, [0.0, 0.0, 0.25, 0.0, 0.0, 0.0].repeat(1024)),
    );
    mixer.add_clip(2, Clip::new(2, 48000, [0.125, 0.25].repeat(1024)));
    source_with(&mut mixer, 7, 1, |_| {});
    play(&mut mixer, 7, command::PLAY, 0.0);
    for clip in [1, 2] {
        assert!(mixer.command(
            7,
            &AudioSourceCommand {
                kind: command::PLAY_ONE_SHOT,
                clip,
                volume_scale: 1.0,
                ..Default::default()
            }
        ));
    }
    // A clip change after admission must preserve ordinary voices and its diagnostic.
    mixer.add_clip(1, Clip::new(9, 48000, vec![0.0; 9 * 1024]));
    let mut output = [0.0; 97 * 2];
    mixer.render(&mut output, 2);
    assert_eq!(mixer.source_state(7).main, voice_state::NONE);
    assert_eq!(mixer.source_state(7).one_shots, 1);
    assert!(output.iter().any(|value| *value != 0.0));
    let params = mixer.sources[&7].params.clone();
    assert_eq!(mixer.update_source(7, params.clone()), INPUT_UNSUPPORTED);
    assert_eq!(mixer.update_source(7, params), 0);
}

#[test]
fn six_input_stereo_balances_sides_and_retains_center_through_live_pan() {
    for one_shot in [false, true] {
        for measured in [false, true] {
            let mut mixer = Mixer::new(MixerConfig {
                sample_rate: 32000,
                buffer_size: 97,
                ..Default::default()
            });
            mixer.output_rules.multichannel_voices = measured;
            let frame = [0.125, -0.25, 0.5, -0.125, 0.25, -0.5];
            let mut samples = frame.repeat(1000);
            // An incomplete trailing input frame is ignored, as for mono/stereo clips.
            samples.extend_from_slice(&[100.0, 100.0, 100.0]);
            mixer.add_clip(1, Clip::new(6, 32000, samples));
            source_with(&mut mixer, 7, 1, |params| {
                params.flags = source_flags::SPATIAL_STEREO;
            });
            let kind = if one_shot {
                command::PLAY_ONE_SHOT
            } else {
                command::PLAY
            };
            assert!(mixer.command(
                7,
                &AudioSourceCommand {
                    kind,
                    clip: 1,
                    volume_scale: 1.0,
                    ..Default::default()
                }
            ));
            let mut output = [0.0; 97 * 2];
            mixer.render(&mut output, 2);
            let expected = if measured {
                [0.4375, -0.3125]
            } else {
                [0.125, -0.25]
            };
            assert_eq!(&output[64 * 2..64 * 2 + 2], &expected);
            source_with(&mut mixer, 7, 1, |params| {
                params.flags = source_flags::SPATIAL_STEREO;
                params.pan_stereo = 1.0;
            });
            crate::tests::allocations::start();
            mixer.render(&mut output, 2);
            let allocated = crate::tests::allocations::finish();
            assert_eq!(allocated, 0);
            let expected_left = if measured { 0.1875 } else { 0.0 };
            assert_eq!(output[64 * 2], expected_left);
            for pair in output.chunks_exact(2) {
                assert_eq!(pair[1], expected[1]);
            }
        }
    }
}

/// Every output layout's row for each of six inputs, after the balance of the source's pan,
/// at the measured pans (tests/projects/audiopitch SIX_LAYOUTS.md: an impulse of 0.25 per
/// input), with a live layout change keeping the voice.
#[test]
fn six_inputs_reach_each_layout_through_its_matrix_after_the_balance() {
    const A: f32 = 0.25;
    // 0.25 * (1 - 0.65), as recorded.
    const P: f32 = 0.087_500_006;
    let rows = |mode, pan: f32| -> Vec<Vec<f32>> {
        let [l, r] = [(1.0 - pan).min(1.0) * A, (1.0 + pan).min(1.0) * A];
        let quad = |g: f32| vec![g, g, 0.0, 0.0];
        let one = |channels: usize, outputs: &[usize], g: f32| {
            (0..channels)
                .map(|c| if outputs.contains(&c) { g } else { 0.0 })
                .collect::<Vec<f32>>()
        };
        match mode {
            speaker_mode::MONO => vec![vec![l], vec![r], vec![A], vec![A], vec![l], vec![r]],
            speaker_mode::QUAD => vec![
                vec![l, 0.0, 0.0, 0.0],
                vec![0.0, r, 0.0, 0.0],
                quad(A * 0.5),
                quad(A * 0.25),
                quad(0.0),
                quad(0.0),
            ],
            speaker_mode::SURROUND => vec![
                one(5, &[0], l),
                one(5, &[1], r),
                one(5, &[2], A),
                one(5, &[], A),
                one(5, &[], l),
                one(5, &[3], r),
            ],
            speaker_mode::MODE_5POINT1 => (0..6)
                .map(|input| one(6, &[input], [l, r, A, A, l, r][input]))
                .collect(),
            speaker_mode::MODE_7POINT1 => (0..6)
                .map(|input| {
                    let outputs: &[usize] = match input {
                        4 => &[4, 6],
                        5 => &[5, 7],
                        _ => &[input],
                    };
                    one(8, outputs, [l, r, A, A, l, r][input])
                })
                .collect(),
            _ => vec![
                vec![l, 0.0],
                vec![0.0, r],
                vec![A * 0.5, A * 0.5],
                vec![A * 0.5, A * 0.5],
                vec![l * 0.5, 0.0],
                vec![0.0, r * 0.5],
            ],
        }
    };
    // The measured rows themselves, as recorded (pan -0.65 at 5.1 and Mono).
    assert_eq!(rows(speaker_mode::MODE_5POINT1, -0.65)[1][1], P);
    assert_eq!(rows(speaker_mode::MONO, 0.65)[4][0], P);
    let modes = [
        speaker_mode::MONO,
        speaker_mode::STEREO,
        speaker_mode::QUAD,
        speaker_mode::SURROUND,
        speaker_mode::MODE_5POINT1,
        speaker_mode::MODE_7POINT1,
        speaker_mode::PROLOGIC,
    ];
    for flags in [0, source_flags::SPATIAL_STEREO] {
        for mode in modes {
            for pan in [0.0, -0.65, 0.65] {
                let mut mixer = Mixer::new(MixerConfig {
                    speaker_mode: mode,
                    ..Default::default()
                });
                mixer.output_rules.multichannel_voices = true;
                let mut samples = vec![0.0; 6 * 1024];
                for input in 0..6 {
                    samples[(128 + 128 * input) * 6 + input] = A;
                }
                mixer.add_clip(1, Clip::new(6, 48000, samples));
                source_with(&mut mixer, 7, 1, |params| {
                    params.flags = flags;
                    params.pan_stereo = pan;
                });
                play(&mut mixer, 7, command::PLAY, 0.0);
                let channels = mixer.config.output_channels();
                let mut output = vec![0.0; 1024 * channels];
                mixer.render(&mut output, channels);
                let expected = rows(mode, pan);
                for (input, row) in expected.iter().enumerate() {
                    let frame = 128 + 128 * input;
                    let got = &output[frame * channels..(frame + 1) * channels];
                    for (g, e) in got.iter().zip(row) {
                        assert!((g - e).abs() < 1e-6, "{mode} {pan} {input}: {got:?}");
                    }
                }
                let impulses: usize = output.iter().filter(|v| **v != 0.0).count();
                let nonzero: usize = expected.iter().flatten().filter(|v| **v != 0.0).count();
                assert_eq!(impulses, nonzero, "{mode} {pan}");
            }
        }
    }
    // A live layout change keeps the voice and maps its later inputs through the new layout.
    let mut mixer = Mixer::new(MixerConfig::default());
    mixer.output_rules.multichannel_voices = true;
    let mut samples = vec![0.0; 6 * 4096];
    samples[1500 * 6 + 5] = A;
    mixer.add_clip(1, Clip::new(6, 48000, samples));
    source_with(&mut mixer, 7, 1, |_| {});
    play(&mut mixer, 7, command::PLAY, 0.0);
    let mut output = vec![0.0; 1024 * 2];
    mixer.render(&mut output, 2);
    mixer.config.speaker_mode = speaker_mode::MODE_7POINT1;
    let mut output = vec![0.0; 1024 * 8];
    mixer.render(&mut output, 8);
    assert_eq!(mixer.source_state(7).main, voice_state::PLAYING);
    assert_eq!(
        &output[476 * 8..477 * 8],
        &[0.0, 0.0, 0.0, 0.0, 0.0, A, 0.0, A]
    );
}

/// Each input of a spatial six-channel voice is panned on its own direction, turned by its
/// share of the spread, and blended with the 2D layout matrix. Rows recorded at 48000 Hz
/// for an impulse of 0.25 per input (tests/projects/audiopitch SIX_SPATIAL.md).
#[test]
fn six_input_spatial_voices_pan_each_input_on_its_turned_direction() {
    const A: f32 = 0.25;
    let cases: [(i32, f32, f32, f32, [f32; 3], &[&[f32]]); 4] = [
        // `context_sixspatial_5_a30_spread90`
        (
            speaker_mode::MODE_5POINT1,
            1.0,
            0.0,
            90.0,
            [1.0, 0.0, 1.732],
            &[
                &[0.0, 0.0262094, 0.122224, 0.125003, 0.0, 0.0],
                &[0.0, 0.123933, 0.0, 0.125003, 0.0, 0.0163177],
                &[0.0, 0.111013, 0.0574607, 0.125003, 0.0, 0.0],
                &[0.0, 0.111013, 0.0574607, 0.125003, 0.0, 0.0],
                &[0.0574607, 0.0, 0.111013, 0.125003, 0.0, 0.0],
                &[0.0, 0.108255, 0.0, 0.125003, 0.0, 0.0625028],
            ],
        ),
        // `context_sixspatial_2_a300_half`
        (
            speaker_mode::STEREO,
            0.5,
            -0.5,
            60.0,
            [-1.732, 0.0, 1.0],
            &[
                &[0.187449, 0.00314211],
                &[0.090556, 0.0711405],
                &[0.139879, 0.0586889],
                &[0.139879, 0.0586889],
                &[0.140626, 0.0],
                &[0.0854476, 0.062011],
            ],
        ),
        // `context_sixspatial_1_centre_half`: at the listener the Mono speaker takes
        // sqrt(2) of every input in 3D.
        (
            speaker_mode::MONO,
            0.5,
            -0.5,
            0.0,
            [0.0, 0.0, 0.0],
            &[
                &[0.301777],
                &[0.239277],
                &[0.301777],
                &[0.301777],
                &[0.301777],
                &[0.239277],
            ],
        ),
        // `context_sixspatial_6_a160_spread200`
        (
            speaker_mode::MODE_7POINT1,
            1.0,
            0.0,
            200.0,
            [0.684, 0.0, -1.879],
            &[
                &[0.0, 0.0, 0.0, 0.125023, 0.0, 0.0786398, 0.0, 0.0971939],
                &[0.0, 0.0, 0.0, 0.125023, 0.120762, 0.0323641, 0.0, 0.0],
                &[0.0, 0.0, 0.0, 0.125023, 0.0528319, 0.113312, 0.0, 0.0],
                &[0.0, 0.0, 0.0, 0.125023, 0.0528319, 0.113312, 0.0, 0.0],
                &[0.0, 0.0884132, 0.0, 0.125023, 0.0, 0.0, 0.0, 0.0883968],
                &[0.0, 0.0, 0.0, 0.125023, 0.0362376, 0.0, 0.119657, 0.0],
            ],
        ),
    ];
    for (mode, blend, pan, spread, [x, y, z], rows) in cases {
        let mut mixer = Mixer::new(MixerConfig {
            speaker_mode: mode,
            ..Default::default()
        });
        mixer.output_rules.multichannel_voices = true;
        let mut samples = vec![0.0; 6 * 1024];
        for input in 0..6 {
            samples[(128 + 128 * input) * 6 + input] = A;
        }
        mixer.add_clip(1, Clip::new(6, 48000, samples));
        source_with(&mut mixer, 7, 1, |params| {
            params.flags = source_flags::SPATIAL_STEREO;
            params.spatial_blend = blend;
            params.pan_stereo = pan;
            params.spread = spread;
            params.position = Vector3 { x, y, z };
        });
        play(&mut mixer, 7, command::PLAY, 0.0);
        let channels = mixer.config.output_channels();
        let mut output = vec![0.0; 1024 * channels];
        mixer.render(&mut output, channels);
        for (input, row) in rows.iter().enumerate() {
            let frame = 128 + 128 * input;
            let got = &output[frame * channels..(frame + 1) * channels];
            for (g, e) in got.iter().zip(*row) {
                assert!((g - e).abs() < 2e-6, "{mode} {input}: {got:?}");
            }
        }
    }
    // A spatial blend curve at zero for this distance keeps the 2D layout matrix, and the
    // same spatial voice is refused only once the layout becomes Prologic.
    let mut mixer = Mixer::new(MixerConfig::default());
    mixer.output_rules.multichannel_voices = true;
    mixer.add_clip(
        1,
        Clip::new(6, 48000, [0.0, 0.0, A, 0.0, 0.0, 0.0].repeat(1024)),
    );
    source_with(&mut mixer, 7, 1, |params| {
        params.flags = source_flags::SPATIAL_STEREO;
        params.spatial_blend_curve = vec![0.0, 0.0];
        params.position = Vector3 {
            x: 3.0,
            y: 0.0,
            z: 0.0,
        };
    });
    play(&mut mixer, 7, command::PLAY, 0.0);
    let mut output = vec![0.0; 256 * 2];
    mixer.render(&mut output, 2);
    assert_eq!(&output[200 * 2..201 * 2], &[A * 0.5, A * 0.5]);
    let params = SourceParams {
        spatial_blend: 1.0,
        ..mixer.sources[&7].params.clone()
    };
    assert_eq!(mixer.update_source(7, params.clone()), 0);
    mixer.config.speaker_mode = speaker_mode::PROLOGIC;
    assert_eq!(mixer.update_source(7, params), INPUT_UNSUPPORTED);
    assert_eq!(mixer.source_state(7).main, voice_state::NONE);
}

/// Clips of other widths, in 2D and spatially, and a streamed six-channel clip read through
/// its PCM reader, as recorded at 48000 Hz for an impulse of 0.25 per input
/// (tests/projects/audiopitch INPUT_CONTEXTS.md).
#[test]
fn multichannel_widths_and_streamed_clips_reach_each_layout_through_measured_gains() {
    const A: f32 = 0.25;
    type Rows = &'static [&'static [f32]];
    // (mode, width, pan, blend, spread, streamed, rows)
    let cases: [(i32, usize, f32, f32, f32, bool, Rows); 6] = [
        // `context_inputs_5_4_pan_right`: a gain's side, not its input, takes the balance.
        (
            speaker_mode::MODE_5POINT1,
            4,
            0.65,
            0.0,
            0.0,
            false,
            &[
                &[0.08750001, 0.0, 0.125, 0.0, 0.0, 0.0],
                &[0.0, 0.25, 0.125, 0.0, 0.0, 0.0],
                &[0.0, 0.0, 0.0, 0.0, 0.08750001, 0.0],
                &[0.0, 0.0, 0.0, 0.25, 0.0, 0.25],
            ],
        ),
        // `context_inputs_2_8_pan_left`
        (
            speaker_mode::STEREO,
            8,
            -0.65,
            0.0,
            0.0,
            false,
            &[
                &[0.25, 0.0],
                &[0.0, 0.08750001],
                &[0.125, 0.125],
                &[0.125, 0.125],
                &[0.125, 0.0],
                &[0.0, 0.04375],
                &[0.1875, 0.0],
                &[0.0, 0.065625],
            ],
        ),
        // `context_inputs_6_5_impulses`: an odd width reaches only LFE, from its fourth input.
        (
            speaker_mode::MODE_7POINT1,
            5,
            0.0,
            0.0,
            0.0,
            false,
            &[
                &[0.0; 8],
                &[0.0; 8],
                &[0.0; 8],
                &[0.0, 0.0, 0.0, 0.25, 0.0, 0.0, 0.0, 0.0],
                &[0.0; 8],
            ],
        ),
        // `context_inputs_3_3_impulses`
        (
            speaker_mode::QUAD,
            3,
            0.0,
            0.0,
            0.0,
            false,
            &[&[0.0; 4], &[0.0; 4], &[0.0; 4]],
        ),
        // `context_inputs_6_8_spatial`
        (
            speaker_mode::MODE_7POINT1,
            8,
            -0.5,
            0.5,
            90.0,
            false,
            &[
                &[
                    0.09375069, 0.06635804, 0.06622538, 0.09375069, 0.0, 0.0, 0.0, 0.0,
                ],
                &[0.0, 0.1349266, 0.0, 0.09375069, 0.0, 0.0, 0.0, 0.03218949],
                &[0.0, 0.09375069, 0.09375069, 0.09375069, 0.0, 0.0, 0.0, 0.0],
                &[0.0, 0.09375069, 0.0, 0.1875014, 0.0, 0.0, 0.0, 0.0],
                &[
                    0.06628703, 0.0, 0.06629648, 0.09375069, 0.09375069, 0.0, 0.0, 0.0,
                ],
                &[
                    0.0, 0.03222299, 0.0, 0.09375069, 0.0, 0.04687534, 0.0, 0.08803903,
                ],
                &[
                    4.671783e-05,
                    0.0,
                    0.09375067,
                    0.09375069,
                    0.0,
                    0.0,
                    0.09375069,
                    0.0,
                ],
                &[0.0, 0.06626094, 0.0, 0.09375069, 0.0, 0.0, 0.0, 0.1131979],
            ],
        ),
        // `context_inputs_5_6_reader_spatial`
        (
            speaker_mode::MODE_5POINT1,
            6,
            -0.5,
            0.5,
            90.0,
            true,
            &[
                &[0.09375069, 0.01965675, 0.09166682, 0.09375069, 0.0, 0.0],
                &[0.0, 0.1398238, 0.0, 0.09375069, 0.0, 0.01223811],
                &[0.0, 0.08325876, 0.1368456, 0.09375069, 0.0, 0.0],
                &[0.0, 0.08325876, 0.0430949, 0.1875014, 0.0, 0.0],
                &[0.0430949, 0.0, 0.08325875, 0.09375069, 0.09375069, 0.0],
                &[0.0, 0.08118988, 0.0, 0.09375069, 0.0, 0.09375173],
            ],
        ),
    ];
    /// A six-channel PCM reader with one impulse per input at frame `128 * (input + 1)`.
    extern "C" fn reader(kind: i32, _: u64, data: *mut f32, frames: i32, channels: i32, at: i64) {
        if kind != callback::PCM_READ {
            return;
        }
        let values = unsafe { std::slice::from_raw_parts_mut(data, (frames * channels) as usize) };
        for (offset, frame) in values.chunks_exact_mut(channels as usize).enumerate() {
            let index = at as usize + offset;
            for (input, value) in frame.iter_mut().enumerate() {
                *value = if index == 128 * (input + 1) { A } else { 0.0 };
            }
        }
    }
    for (mode, width, pan, blend, spread, streamed, rows) in cases {
        let mut mixer = Mixer::new(MixerConfig {
            speaker_mode: mode,
            ..Default::default()
        });
        mixer.output_rules.multichannel_voices = true;
        let mut samples = vec![0.0; width * 2048];
        for input in 0..width {
            samples[(128 + 128 * input) * width + input] = A;
        }
        let mut clip = Clip::new(width, 48000, samples);
        if streamed {
            clip.samples.clear();
            clip.stream = true;
            mixer.set_callback(Some(reader));
        }
        mixer.add_clip(1, clip);
        source_with(&mut mixer, 7, 1, |params| {
            params.flags = source_flags::SPATIAL_STEREO;
            params.pan_stereo = pan;
            params.spatial_blend = blend;
            params.spread = spread;
            params.position = Vector3 {
                x: 1.0,
                y: 0.0,
                z: 1.732,
            };
        });
        play(&mut mixer, 7, command::PLAY, 0.0);
        let channels = mixer.config.output_channels();
        let mut output = vec![0.0; 2048 * channels];
        mixer.render(&mut output, channels);
        for (input, row) in rows.iter().enumerate() {
            let frame = 128 + 128 * input;
            let got = &output[frame * channels..(frame + 1) * channels];
            for (g, e) in got.iter().zip(*row) {
                assert!((g - e).abs() < 2e-6, "{mode} {width} {input}: {got:?}");
            }
        }
        let nonzero = rows
            .iter()
            .flat_map(|row| row.iter())
            .filter(|v| **v != 0.0)
            .count();
        assert_eq!(
            output.iter().filter(|v| **v != 0.0).count(),
            nonzero,
            "{mode} {width}"
        );
    }
    // A layout the tables do not list (such as the obsolete Raw mode) takes the Stereo gains.
    let flat = spatial::Panning {
        volume: 1.0,
        ..Default::default()
    };
    assert_eq!(
        input_matrix(6, 0, None, &flat, 0.0, 1.0),
        input_matrix(6, speaker_mode::STEREO, None, &flat, 0.0, 1.0)
    );
}

#[test]
fn decoded_input_lane_resampling_preserves_endpoints_and_empty_clips() {
    let clip = Clip::new(
        6,
        32000,
        vec![1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 2.0, 4.0, 6.0, 8.0, 10.0, 12.0],
    );
    assert_eq!(
        decoded_voice_frame::<6>(&clip, None, 0.5, false, true, true),
        [1.5, 3.0, 4.5, 6.0, 7.5, 9.0]
    );
    assert_eq!(
        decoded_voice_frame::<6>(&clip, None, 1.5, true, true, true),
        [1.5, 3.0, 4.5, 6.0, 7.5, 9.0]
    );
    assert_eq!(
        decoded_voice_frame::<6>(&Clip::new(6, 32000, vec![]), None, 0.5, true, true, true),
        [0.0; 6]
    );
}

#[test]
fn command_receipt_tracks_play_admission_without_polling_voice_counts() {
    let mut m = mixer();
    source_with(&mut m, 1, 99, |_| {});
    let play = AudioSourceCommand {
        kind: command::PLAY,
        ..Default::default()
    };
    let shot = AudioSourceCommand {
        kind: command::PLAY_ONE_SHOT,
        clip: 99,
        ..Default::default()
    };
    assert!(!m.command(1, &play));
    assert!(!m.command(1, &shot));
    m.add_clip(99, ramp_clip(100, 1000));
    assert!(m.command(1, &play));
    assert!(m.command(1, &shot));
    m.release_clip(99);
    assert!(!m.command(1, &shot));
    assert!(!m.command(1, &play));
}

fn mono_gain(age: usize) -> f32 {
    if age >= 64 {
        return std::f32::consts::FRAC_1_SQRT_2;
    }
    (0..age).fold(0.0, |gain, _| gain + std::f32::consts::FRAC_1_SQRT_2 / 64.0)
}

fn mono_sample(value: f32, age: usize) -> f32 {
    value * mono_gain(age)
}

fn mixer() -> Mixer {
    Mixer::new(MixerConfig {
        sample_rate: 1000,
        ..MixerConfig::default()
    })
}

fn play(m: &mut Mixer, handle: u64, kind: i32, time: f64) {
    m.command(
        handle,
        &AudioSourceCommand {
            kind,
            time,
            ..Default::default()
        },
    );
}

fn source_with(m: &mut Mixer, handle: u64, clip: u64, f: impl FnOnce(&mut SourceParams)) {
    let mut params = SourceParams {
        clip,
        ..SourceParams::default()
    };
    f(&mut params);
    m.update_source(handle, params);
}

fn ramp_clip(frames: usize, rate: u32) -> Clip {
    Clip::new(
        1,
        rate,
        (0..frames).map(|i| i as f32 / frames as f32).collect(),
    )
}

#[test]
fn a_voice_plays_its_clip_and_ends() {
    let mut m = mixer();
    m.add_clip(1, ramp_clip(100, 1000));
    source_with(&mut m, 7, 1, |_| {});
    play(&mut m, 7, command::PLAY, 0.0);
    assert_eq!(m.source_state(7).main, voice_state::PLAYING);
    let mut out = vec![0.0; 60 * 2];
    m.render(&mut out, 2);
    // Equal-power mono center and the independently measured startup fade.
    assert_eq!(out[10 * 2], mono_sample(0.1, 10));
    assert_eq!(out[10 * 2 + 1], mono_sample(0.1, 10));
    assert_eq!(m.source_state(7).position, 60.0);
    m.render(&mut out, 2);
    assert_eq!(m.source_state(7).main, voice_state::NONE);
    assert_eq!(m.source_state(7).position, 0.0);
    // The rest after the end is silent.
    assert_eq!(out[50 * 2], 0.0);
}

/// A virtual advance of 40.96 s (at 1000 Hz, 1024-frame buffers) after a source starts a 60 s
/// clip with a script filter, a 5 s clip and one scheduled at 10 s, against the same span
/// mixed whole.
fn stalled(catch_up: bool, listener_script: bool) -> (Mixer, i64, i64) {
    use std::cell::Cell;
    thread_local! {
        static SOURCE: Cell<i64> = const { Cell::new(0) };
        static LISTENER: Cell<i64> = const { Cell::new(0) };
    }
    extern "C" fn script(kind: i32, _: u64, _: *mut f32, _: i32, _: i32, _: i64) {
        match kind {
            callback::SOURCE_FILTER => SOURCE.with(|c| c.set(c.get() + 1)),
            callback::LISTENER_FILTER => LISTENER.with(|c| c.set(c.get() + 1)),
            _ => {}
        }
    }
    SOURCE.with(|c| c.set(0));
    LISTENER.with(|c| c.set(0));
    let mut m = mixer();
    m.discard_output = true;
    m.set_callback(Some(script));
    m.listener_filter = listener_script;
    let mut out = [0.0; 4];
    // The listener's output data is read, so the virtual device mixes.
    m.output_data(0, 0, &mut out, -1);
    m.add_clip(1, ramp_clip(60_000, 1000));
    m.add_clip(2, ramp_clip(5_000, 1000));
    source_with(&mut m, 7, 1, |p| p.flags = source_flags::FILTER);
    source_with(&mut m, 8, 2, |_| {});
    source_with(&mut m, 9, 1, |_| {});
    play(&mut m, 7, command::PLAY, 0.0);
    play(&mut m, 8, command::PLAY, 0.0);
    play(&mut m, 9, command::PLAY, 10.0);
    let frames = 40 * 1024;
    if catch_up {
        m.advance_virtual(frames);
    } else {
        m.advance(frames);
    }
    (m, SOURCE.with(Cell::get), LISTENER.with(Cell::get))
}

#[test]
fn a_stall_is_caught_up_with_every_source_and_filter_as_when_mixed() {
    let (mut whole, filtered_whole, _) = stalled(false, false);
    let (mut caught, filtered, _) = stalled(true, false);
    // Only the window (16384 frames: the output ring, in whole 1024-frame buffers) was mixed.
    assert_eq!(whole.mixed_frames, 40 * 1024);
    assert_eq!(caught.mixed_frames, 16 * 1024);
    assert_eq!(caught.frames, whole.frames);
    // The filtered source called its script for every buffer of the stall.
    assert_eq!(filtered, filtered_whole);
    assert!(filtered >= 40);
    for handle in [7, 8, 9] {
        let (a, b) = (whole.source_state(handle), caught.source_state(handle));
        assert_eq!(
            (a.main, a.position),
            (b.main, b.position),
            "source {handle}"
        );
    }
    assert_eq!(caught.source_state(8).main, voice_state::NONE);
    assert_eq!(caught.source_state(9).main, voice_state::PLAYING);
    // The window was mixed whole: the listener's output data is the same.
    let (mut a, mut b) = (vec![0.0; 4096], vec![0.0; 4096]);
    whole.output_data(0, 0, &mut a, -1);
    caught.output_data(0, 0, &mut b, -1);
    assert_eq!(a, b);
    assert!(b.iter().any(|v| *v != 0.0));
}

#[test]
fn an_observed_group_is_mixed_for_every_buffer_of_a_stall() {
    use std::cell::Cell;
    thread_local! {
        static OBSERVED: Cell<i64> = const { Cell::new(0) };
    }
    extern "C" fn script(kind: i32, _: u64, _: *mut f32, _: i32, _: i32, _: i64) {
        if kind == callback::GROUP_OUTPUT {
            OBSERVED.with(|c| c.set(c.get() + 1));
        }
    }
    let run = |catch_up: bool| {
        OBSERVED.with(|c| c.set(0));
        let mut m = mixer();
        m.discard_output = true;
        m.set_callback(Some(script));
        let mut group = filter_group(3, 0, "Attenuation");
        group.mixer = 3;
        group.observe = true;
        m.configure_group(group).unwrap();
        m.add_clip(1, ramp_clip(60_000, 1000));
        source_with(&mut m, 7, 1, |p| p.group = 3);
        play(&mut m, 7, command::PLAY, 0.0);
        if catch_up {
            m.advance_virtual(40 * 1024);
        } else {
            m.advance(40 * 1024);
        }
        (m.mixed_frames, OBSERVED.with(Cell::get))
    };
    let (mixed, observed) = run(true);
    assert_eq!(mixed, 40 * 1024);
    assert_eq!((mixed, observed), run(false));
}

#[test]
fn a_listener_script_filter_is_called_for_every_buffer_of_a_stall() {
    let (caught, _, heard) = stalled(true, true);
    assert_eq!(caught.mixed_frames, 40 * 1024);
    assert_eq!(heard, stalled(false, true).2);
}

#[test]
fn decoded_rate_ratio_precision_is_selected_before_voice_advance() {
    for (clip_rate, output_rate) in [(48000, 44100), (22050, 32000), (44100, 48000)] {
        for measured in [false, true] {
            let mut m = Mixer::new(MixerConfig {
                sample_rate: output_rate,
                ..MixerConfig::default()
            });
            m.add_clip(1, Clip::new(2, clip_rate, vec![0.25; 8192]));
            source_with(&mut m, 7, 1, |p| {
                p.pitch = 0.7;
                if measured {
                    p.flags |= source_flags::DECODED_RESAMPLING;
                }
            });
            play(&mut m, 7, command::PLAY, 0.0);
            m.render(&mut vec![0.0; 1024], 2);
            let ratio = if measured {
                (clip_rate as f32 / output_rate as f32) as f64
            } else {
                clip_rate as f64 / output_rate as f64
            };
            let step = if measured {
                0.7_f32 as f64 * ratio
            } else {
                0.7_f32 as f64 * clip_rate as f64 / output_rate as f64
            };
            let expected = (0..512).fold(0.0, |position, _| position + step);
            assert_eq!(m.source_state(7).position, expected);
        }
    }
}

#[test]
fn decoded_endpoint_holds_until_end_while_loops_interpolate_across_wrap() {
    for channels in [1, 2] {
        for looping in [false, true] {
            for measured in [false, true] {
                let mut m = mixer();
                let pcm = (0..100)
                    .flat_map(|i| std::iter::repeat_n(i as f32 / 100.0, channels))
                    .collect();
                m.add_clip(1, Clip::new(channels, 1000, pcm));
                source_with(&mut m, 7, 1, |p| {
                    p.pitch = 0.5;
                    if looping {
                        p.flags |= source_flags::LOOP;
                    }
                    if measured {
                        p.flags |= source_flags::DECODED_RESAMPLING;
                    }
                });
                play(&mut m, 7, command::PLAY, 0.0);
                let mut out = vec![0.0; 202 * 2];
                m.render(&mut out, 2);
                let gain = if channels == 1 { mono_gain(199) } else { 1.0 };
                let last = if measured && !looping { 0.99 } else { 0.495 };
                assert_eq!(out[199 * 2], last * gain);
                assert_eq!(out[198 * 2], 0.99 * gain);
                assert_eq!(out[200 * 2], 0.0);
                if !looping {
                    assert_eq!(out[201 * 2], 0.0);
                } else {
                    assert_eq!(out[201 * 2], 0.005 * gain);
                }
            }
        }
    }
}

#[test]
fn measured_gain_changes_cross_device_periods_and_pick_each_voices_layout() {
    fn setup() -> Mixer {
        let mut m = Mixer::new(MixerConfig {
            sample_rate: 48000,
            ..MixerConfig::default()
        });
        m.add_clip(1, Clip::new(1, 48000, vec![0.5; 4096]));
        m.add_clip(2, Clip::new(2, 48000, [0.25, -0.125].repeat(4096)));
        source_with(&mut m, 7, 1, |p| {
            p.flags |= source_flags::SPATIAL_STEREO | source_flags::DECODED_RESAMPLING;
            p.spatial_blend = 1.0;
            p.position.z = 5.0;
            p.min_distance = 1.0;
            p.max_distance = 20.0;
            p.rolloff_mode = spatial::LINEAR;
        });
        play(&mut m, 7, command::PLAY, 0.0);
        m.render(&mut vec![0.0; 256 * 2], 2);
        m.sources.get_mut(&7).unwrap().params.position.z = 10.0;
        m
    }
    let mut whole = setup();
    let mut expected = vec![0.0; 105 * 2];
    whole.render(&mut expected, 2);
    // Native step-distance Master floats, independent of the render partition.
    assert_eq!(expected[0], 0.2791211);
    assert_eq!(expected[2], 0.27766734);
    assert_eq!(expected[64 * 2], 0.18608074);
    let mut split = setup();
    let mut actual = Vec::new();
    for frames in [17, 31, 5, 11, 41] {
        let mut out = vec![0.0; frames * 2];
        split.render(&mut out, 2);
        actual.extend(out);
    }
    assert_eq!(actual, expected);
    whole.command(
        7,
        &AudioSourceCommand {
            kind: command::PLAY_ONE_SHOT,
            clip: 2,
            volume_scale: 0.5,
            ..Default::default()
        },
    );
    let mut mixed = vec![0.0; 256 * 2];
    whole.render(&mut mixed, 2);
    // The stereo one-shot sums two independent inputs; the main mono voice uses one.
    let target = 0.18608074 + (0.25 - 0.125) * 0.37216148 * 0.5;
    assert_eq!(mixed[200 * 2], target);
    assert_eq!(mixed[200 * 2 + 1], target);
}

#[test]
fn measured_playback_composes_frequency_before_rate_conversion_and_caps_extremes() {
    let pitch = PlaybackPitch {
        source: 1.5,
        group: 1.0,
        doppler: 1.0,
    };
    assert_eq!(pitch.step(44100, 48000, true, true), 1.3781249523162842);
    // An ordinary pitch and a Doppler shift share the same frequency limit.
    for (source, doppler) in [(30.0, 1.0), (1.0, 30.0), (-30.0, 1.0)] {
        let pitch = PlaybackPitch {
            source,
            doppler,
            group: 1.0,
        };
        for rate in [44100, 48000] {
            let mut m = Mixer::new(MixerConfig {
                sample_rate: rate,
                ..Default::default()
            });
            let mut data = vec![0.0; 32768];
            data[1024..].fill(0.25);
            m.add_clip(1, Clip::new(1, rate, data));
            source_with(&mut m, 7, 1, |p| {
                p.flags |= source_flags::SPATIAL_STEREO;
                p.pitch = source;
                p.spatial_blend = 1.0;
                p.position.z = 2000.0;
                p.velocity.z = -340.0 * (doppler - 1.0);
                p.rolloff_mode = spatial::CUSTOM;
            });
            assert_eq!(
                pitch.step(rate, rate, true, false).abs(),
                (1_000_000.0f32 / rate as f32) as f64
            );
            if source < 0.0 {
                continue;
            }
            play(&mut m, 7, command::PLAY, 0.0);
            let mut out = vec![0.0; 128 * 2];
            m.render(&mut out, 2);
            let first = out.chunks_exact(2).position(|x| x[0] != 0.0).unwrap();
            assert_eq!(first, if rate == 48000 { 50 } else { 46 });
        }
    }
}

#[test]
fn measured_non_looping_lookahead_reads_the_first_frame_then_stops() {
    let mut m = mixer();
    m.add_clip(1, Clip::new(2, 1000, [0.25, -0.125].repeat(100)));
    m.clip_store.write().unwrap().clip_mut(1).unwrap().samples[0] = 0.75;
    source_with(&mut m, 7, 1, |p| {
        p.flags |= source_flags::SPATIAL_STEREO | source_flags::DECODED_RESAMPLING;
        p.pitch = 0.5;
    });
    play(&mut m, 7, command::PLAY, 0.0);
    let mut out = vec![0.0; 202 * 2];
    m.render(&mut out, 2);
    assert_eq!(out[199 * 2], 0.5);
    assert_eq!(out[200 * 2], 0.0);
    assert_eq!(m.source_state(7).main, voice_state::NONE);
}

#[test]
fn looping_wraps_and_pitch_scales_the_rate() {
    let mut m = mixer();
    m.add_clip(1, ramp_clip(100, 1000));
    source_with(&mut m, 7, 1, |p| {
        p.flags = source_flags::LOOP;
        p.pitch = 2.0;
    });
    play(&mut m, 7, command::PLAY, 0.0);
    m.advance(70);
    let state = m.source_state(7);
    assert_eq!(state.main, voice_state::PLAYING);
    assert_eq!(state.position, 40.0);
}

#[test]
fn a_clip_at_another_rate_is_resampled() {
    let mut m = mixer();
    m.add_clip(1, ramp_clip(100, 500));
    source_with(&mut m, 7, 1, |_| {});
    play(&mut m, 7, command::PLAY, 0.0);
    let mut out = vec![0.0; 3 * 2];
    m.render(&mut out, 2);
    // Half a source frame per output frame, interpolated.
    assert!((out[2] - 0.005 * mono_gain(1)).abs() < 1e-6);
    assert_eq!(m.source_state(7).position, 1.5);
    // 100 frames at 500 Hz last 200 output frames.
    m.advance(196);
    assert_eq!(m.source_state(7).main, voice_state::PLAYING);
    m.advance(1);
    assert_eq!(m.source_state(7).main, voice_state::NONE);
}

#[test]
fn negative_pitch_plays_backwards_from_the_end() {
    let mut m = mixer();
    m.add_clip(1, ramp_clip(100, 1000));
    source_with(&mut m, 7, 1, |p| p.pitch = -1.0);
    play(&mut m, 7, command::PLAY, 0.0);
    let mut out = vec![0.0; 10 * 2];
    m.render(&mut out, 2);
    assert_eq!(m.source_state(7).position, 90.0);
    assert!(
        (out[5 * 2] - 0.95 * mono_gain(5)).abs() < 1e-6,
        "{}",
        out[5 * 2]
    );
    m.advance(91);
    assert_eq!(m.source_state(7).main, voice_state::NONE);
}

#[test]
fn scheduled_play_starts_on_its_frame() {
    let mut m = mixer();
    m.add_clip(1, Clip::new(1, 1000, vec![1.0; 50]));
    source_with(&mut m, 7, 1, |_| {});
    play(&mut m, 7, command::PLAY, 0.105);
    assert_eq!(m.source_state(7).main, voice_state::SCHEDULED);
    let mut out = vec![0.0; 110 * 2];
    m.render(&mut out, 2);
    assert_eq!(out[104 * 2], 0.0);
    // The complete Native scheduled controls start at full gain after silent lead-in.
    assert_eq!(out[105 * 2], mono_gain(105));
    assert_eq!(out[106 * 2], mono_gain(106));
    assert_eq!(m.source_state(7).main, voice_state::PLAYING);
    assert_eq!(m.source_state(7).position, 5.0);
    // A scheduled end stops it on its frame.
    play(&mut m, 7, command::SET_SCHEDULED_END, 0.120);
    m.render(&mut out[..40], 2);
    assert_eq!(out[9 * 2], mono_gain(119));
    assert_eq!(out[10 * 2], 0.0);
    assert_eq!(m.source_state(7).main, voice_state::NONE);
}

#[test]
fn scheduled_start_edits_follow_audio_update_publication() {
    for measured in [false, true] {
        for restart in [false, true] {
            for edit_after_update in [false, true] {
                let mut m = Mixer::new(MixerConfig {
                    sample_rate: 32000,
                    buffer_size: 97,
                    ..MixerConfig::default()
                });
                if measured {
                    m.output_rules = unbound_compat::AudioOutputRules::for_version(
                        unbound_compat::UnityVersion::new(6000, 0, 71),
                    );
                }
                m.defer_voice_submission = true;
                m.add_clip(1, Clip::new(2, 32000, vec![0.25; 800]));
                source_with(&mut m, 7, 1, |_| {});
                play(&mut m, 7, command::PLAY, 300.75 / 32000.0);
                if restart {
                    play(&mut m, 7, command::PLAY, 300.75 / 32000.0);
                }
                if edit_after_update {
                    m.update_suspension();
                }
                play(&mut m, 7, command::SET_SCHEDULED_START, 100.75 / 32000.0);
                play(&mut m, 7, command::SET_SCHEDULED_END, 350.75 / 32000.0);
                m.update_suspension();
                let mut out = vec![0.0; 800];
                m.render(&mut out, 2);
                let first = out.chunks_exact(2).position(|frame| frame[0] != 0.0);
                let expected = if !measured {
                    101
                } else if edit_after_update {
                    100
                } else {
                    300
                };
                assert_eq!(first, Some(expected));
                assert_eq!(out[expected * 2], 0.25);
                assert_eq!(out[349 * 2], 0.25);
                assert_eq!(out[350 * 2], 0.0);
                assert_eq!(m.source_state(7).main, voice_state::NONE);
            }
        }
    }
}

#[test]
fn fractional_delays_count_whole_frames_from_the_current_clock() {
    for measured in [false, true] {
        let mut m = Mixer::new(MixerConfig {
            sample_rate: 32000,
            buffer_size: 97,
            ..MixerConfig::default()
        });
        if measured {
            m.output_rules = unbound_compat::AudioOutputRules::for_version(
                unbound_compat::UnityVersion::new(6000, 0, 71),
            );
        }
        m.advance(17);
        m.add_clip(1, Clip::new(2, 32000, vec![0.25; 400]));
        source_with(&mut m, 7, 1, |_| {});
        play(&mut m, 7, command::PLAY, -100.75 / 32000.0);
        let mut out = vec![0.0; 300];
        m.render(&mut out, 2);
        let first = out.chunks_exact(2).position(|frame| frame[0] != 0.0);
        let expected = if measured { 100 } else { 101 };
        assert_eq!(first, Some(expected));
        assert_eq!(out[expected * 2], 0.25);
        assert_eq!(m.source_state(7).position, (150 - expected) as f64);
    }
}

#[test]
fn delayed_play_counts_from_now() {
    let mut m = mixer();
    m.add_clip(1, Clip::new(1, 1000, vec![1.0; 50]));
    source_with(&mut m, 7, 1, |_| {});
    m.advance(30);
    play(&mut m, 7, command::PLAY, -0.02);
    m.advance(19);
    assert_eq!(m.source_state(7).main, voice_state::SCHEDULED);
    m.advance(1);
    assert_eq!(m.source_state(7).main, voice_state::PLAYING);
}

#[test]
fn pause_holds_the_position_and_play_resumes() {
    let mut m = mixer();
    m.add_clip(1, ramp_clip(100, 1000));
    source_with(&mut m, 7, 1, |_| {});
    play(&mut m, 7, command::PLAY, 0.0);
    m.advance(20);
    play(&mut m, 7, command::PAUSE, 0.0);
    m.advance(20);
    assert_eq!(m.source_state(7).main, voice_state::PAUSED);
    assert_eq!(m.source_state(7).position, 20.0);
    play(&mut m, 7, command::PLAY, 0.0);
    m.advance(10);
    assert_eq!(m.source_state(7).position, 30.0);
    // Play while playing restarts.
    play(&mut m, 7, command::PLAY, 0.0);
    assert_eq!(m.source_state(7).position, 0.0);
}

#[test]
fn seeking_while_stopped_sets_where_play_starts() {
    let mut m = mixer();
    m.add_clip(1, ramp_clip(100, 1000));
    source_with(&mut m, 7, 1, |_| {});
    play(&mut m, 7, command::SEEK, 40.0);
    assert_eq!(m.source_state(7).position, 40.0);
    play(&mut m, 7, command::PLAY, 0.0);
    m.advance(10);
    assert_eq!(m.source_state(7).position, 50.0);
    play(&mut m, 7, command::STOP, 0.0);
    assert_eq!(m.source_state(7).position, 0.0);
}

#[test]
fn one_shots_mix_on_top_and_end_by_themselves() {
    let mut m = mixer();
    m.add_clip(1, Clip::new(1, 1000, vec![0.25; 100]));
    m.add_clip(2, Clip::new(1, 1000, vec![0.5; 10]));
    source_with(&mut m, 7, 1, |_| {});
    play(&mut m, 7, command::PLAY, 0.0);
    m.command(
        7,
        &AudioSourceCommand {
            kind: command::PLAY_ONE_SHOT,
            clip: 2,
            volume_scale: 0.5,
            ..Default::default()
        },
    );
    let mut out = vec![0.0; 20 * 2];
    m.render(&mut out, 2);
    assert_eq!(out[5 * 2], 0.5 * mono_gain(5));
    assert_eq!(out[15 * 2], 0.25 * mono_gain(15));
    assert_eq!(m.source_state(7).one_shots, 0);
}

#[test]
fn volume_mute_groups_and_listener_volume_scale_the_output() {
    let mut m = mixer();
    m.add_clip(1, Clip::new(1, 1000, vec![1.0; 100]));
    source_with(&mut m, 7, 1, |p| {
        p.volume = 0.5;
        p.group = 3;
    });
    m.update_group(3, 0.5, 1.0);
    m.listener_volume = 0.5;
    play(&mut m, 7, command::PLAY, 0.0);
    let mut out = vec![0.0; 4];
    m.render(&mut out, 2);
    assert_eq!(out[2], 0.125 * mono_gain(1));
    source_with(&mut m, 7, 1, |p| {
        p.volume = 0.5;
        p.group = 3;
        p.flags = source_flags::IGNORE_LISTENER_VOLUME;
    });
    m.render(&mut out, 2);
    assert_eq!(out[2], 0.25 * mono_gain(3));
    source_with(&mut m, 7, 1, |p| p.flags = source_flags::MUTE);
    m.render(&mut out, 2);
    assert_eq!(out[2], 0.0);
    // Muted sources keep playing.
    assert_eq!(m.source_state(7).position, 6.0);
}

#[test]
fn listener_pause_holds_sources_unless_they_ignore_it() {
    let mut m = mixer();
    m.add_clip(1, ramp_clip(100, 1000));
    source_with(&mut m, 7, 1, |_| {});
    source_with(&mut m, 8, 1, |p| {
        p.flags = source_flags::IGNORE_LISTENER_PAUSE
    });
    play(&mut m, 7, command::PLAY, 0.0);
    play(&mut m, 8, command::PLAY, 0.0);
    m.listener_paused = true;
    m.advance(10);
    assert_eq!(m.source_state(7).position, 0.0);
    assert_eq!(m.source_state(8).position, 10.0);
}

#[test]
fn sources_beyond_the_real_voice_count_go_virtual() {
    let mut m = Mixer::new(MixerConfig {
        sample_rate: 1000,
        real_voices: 1,
        ..MixerConfig::default()
    });
    m.add_clip(1, Clip::new(1, 1000, vec![1.0; 100]));
    source_with(&mut m, 7, 1, |p| p.priority = 200);
    source_with(&mut m, 8, 1, |p| p.priority = 0);
    play(&mut m, 7, command::PLAY, 0.0);
    play(&mut m, 8, command::PLAY, 0.0);
    let mut out = vec![0.0; 4];
    m.render(&mut out, 2);
    assert_eq!(out[2], mono_gain(1));
    assert_eq!(m.source_state(7).is_virtual, 1);
    assert_eq!(m.source_state(8).is_virtual, 0);
    // Virtual voices still advance.
    assert_eq!(m.source_state(7).position, 2.0);
}

#[test]
fn clip_data_wraps_around() {
    let mut m = mixer();
    m.add_clip(1, Clip::new(2, 1000, vec![0.0, 1.0, 2.0, 3.0, 4.0, 5.0]));
    let mut data = [0.0; 4];
    assert!(m.clip_data(1, 2, &mut data, false));
    assert_eq!(data, [4.0, 5.0, 0.0, 1.0]);
    let mut data = [9.0, 9.0];
    assert!(m.clip_data(1, 1, &mut data, true));
    assert_eq!(
        m.clip_store.read().unwrap().clip(1).unwrap().samples,
        [0.0, 1.0, 9.0, 9.0, 4.0, 5.0]
    );
}

#[test]
fn output_data_returns_the_latest_samples() {
    let mut m = mixer();
    m.add_clip(1, ramp_clip(100, 1000));
    source_with(&mut m, 7, 1, |p| p.flags = source_flags::KEEP_OUTPUT);
    play(&mut m, 7, command::PLAY, 0.0);
    m.advance(10);
    let mut out = [0.0; 4];
    assert!(m.output_data(7, 0, &mut out, -1));
    assert_eq!(
        out,
        [
            mono_sample(0.06, 6),
            mono_sample(0.07, 7),
            mono_sample(0.08, 8),
            mono_sample(0.09, 9)
        ]
    );
    assert!(m.output_data(0, 1, &mut out, -1));
    assert_eq!(out[3], mono_sample(0.09, 9));
}

#[test]
fn gain_changes_ramp_over_a_block() {
    let mut m = mixer();
    m.add_clip(1, Clip::new(1, 1000, vec![1.0; 1000]));
    source_with(&mut m, 7, 1, |_| {});
    play(&mut m, 7, command::PLAY, 0.0);
    let mut out = vec![0.0; 4 * 2];
    m.render(&mut out, 2);
    source_with(&mut m, 7, 1, |p| p.volume = 0.0);
    m.render(&mut out, 2);
    assert_eq!(out[0], 0.75 * mono_gain(4));
    assert_eq!(out[3 * 2], 0.0);
}
fn filter_group(handle: u64, parent: u64, kind: &str) -> GroupSpec {
    serde_json::from_value(serde_json::json!({
        "handle": handle, "parent": parent, "muted": false, "bypass": false,
        "effects": [{ "id": format!("effect-{handle}"), "kind": kind,
            "cutoff": 1000.0, "resonance": 1.0 }]
    }))
    .unwrap()
}

#[test]
fn routed_voice_submission_waits_for_an_audio_update_without_shifting_the_clip() {
    let mut m = Mixer::new(MixerConfig::default());
    let mut group = filter_group(3, 0, "Attenuation");
    group.mixer = 3;
    group.effects[0].gain = 1.0;
    m.configure_group(group).unwrap();
    m.add_clip(1, Clip::new(2, 48000, vec![0.125; 4096 * 2]));
    source_with(&mut m, 7, 1, |p| p.group = 3);
    play(&mut m, 7, command::PLAY, 0.0);
    let mut output = vec![0.0; 2048];
    for _ in 0..10 {
        m.render(&mut output, 2);
    }
    assert!(output.iter().all(|x| *x == 0.0));
    assert_eq!(m.source_state(7).main, voice_state::PLAYING);
    assert_eq!(m.source_state(7).position, 0.0);
    m.update_suspension();
    m.render(&mut output, 2);
    assert!(output.iter().any(|x| *x > 0.1));
    assert_eq!(m.source_state(7).position, 1024.0);
}

#[test]
fn captured_listener_delivery_uses_dsp_buffers_and_preserves_pcm_and_partial_suffixes() {
    use std::cell::RefCell;
    thread_local! { static SIZES: RefCell<Vec<i32>> = const { RefCell::new(Vec::new()) }; }
    extern "C" fn listener(kind: i32, _: u64, data: *mut f32, frames: i32, channels: i32, _: i64) {
        if kind != callback::LISTENER_FILTER {
            return;
        }
        SIZES.with(|sizes| sizes.borrow_mut().push(frames));
        let values = unsafe { std::slice::from_raw_parts_mut(data, (frames * channels) as usize) };
        for value in values {
            *value *= 0.5;
        }
    }
    fn prepared() -> Mixer {
        let mut m = Mixer::new(MixerConfig::default());
        m.add_clip(1, Clip::new(2, 48000, vec![0.25; 8192 * 2]));
        source_with(&mut m, 7, 1, |_| {});
        play(&mut m, 7, command::PLAY, 0.0);
        m
    }
    let mut control = prepared();
    let mut expected = vec![0.0; 4096];
    control.render(&mut expected, 2);
    for sample in &mut expected {
        *sample = capture::pcm16(*sample * 0.5);
    }
    let mut m = prepared();
    m.set_callback(Some(listener));
    m.listener_filter = true;
    let output = m.capture(4097, Vec::new()).unwrap();
    assert_eq!(output.samples, expected);
    assert_eq!(m.frames(), 2048);
    SIZES.with(|sizes| assert_eq!(*sizes.borrow(), [1024, 1024]));
    // The capture frontier does not alter the device/direct DSP callback path.
    m.render(&mut vec![0.0; 512], 2);
    SIZES.with(|sizes| assert_eq!(*sizes.borrow(), [1024, 1024, 256]));
}

#[test]
fn listener_components_interleave_three_scripts_without_changing_callback_periods() {
    use std::cell::RefCell;
    thread_local! { static CALLS: RefCell<Vec<(usize, i32)>> = const { RefCell::new(Vec::new()) }; }
    extern "C" fn scripts(
        kind: i32,
        handle: u64,
        data: *mut f32,
        frames: i32,
        channels: i32,
        arg: i64,
    ) {
        if kind != callback::LISTENER_FILTER {
            return;
        }
        assert_eq!(handle, 73);
        let first = if arg == 0 {
            0
        } else {
            (arg as u32 - 1) as usize
        };
        let end = if arg == 0 {
            3
        } else {
            ((arg >> 32) as usize).min(3)
        };
        let output = unsafe { std::slice::from_raw_parts_mut(data, (frames * channels) as usize) };
        for script in first..end {
            CALLS.with(|calls| calls.borrow_mut().push((script, frames)));
            match script {
                0 => {
                    output.fill(0.0);
                    for channel in 0..channels as usize {
                        output[10 * channels as usize + channel] =
                            if channel % 2 == 0 { 1.0 } else { 0.0 };
                    }
                }
                1 => output.iter_mut().for_each(|value| *value = -*value + 1.0),
                2 => output
                    .iter_mut()
                    .for_each(|value| *value = *value * 0.25 - 0.03125),
                _ => unreachable!(),
            }
        }
    }
    for period in [97_usize, 600] {
        for mode in [
            speaker_mode::MONO,
            speaker_mode::STEREO,
            speaker_mode::MODE_5POINT1,
        ] {
            for capture in [false, true] {
                CALLS.with(|calls| calls.borrow_mut().clear());
                let mut mixer = Mixer::new(MixerConfig {
                    sample_rate: 32000,
                    buffer_size: period as u32,
                    speaker_mode: mode,
                    ..Default::default()
                });
                mixer.surround_effects = true;
                mixer.listener_chain_measured = true;
                mixer.listener_plan = 73;
                mixer.listener_filter = true;
                mixer.set_callback(Some(scripts));
                let descriptor = |id, before| AudioFilterDescriptor {
                    delay: 1.0,
                    decay: 0.0,
                    dry_mix: 0.0,
                    wet_mix: 1.0,
                    ..component(id, filter_kind::ECHO, filter_stage::listener(before))
                };
                mixer.update_listener_filters(
                    Ok(vec![descriptor(1, 1), descriptor(2, 2)]),
                    true,
                    true,
                );
                let channels = mixer.config.output_channels();
                let segments: Vec<usize> = if capture {
                    vec![period]
                } else {
                    (0..period)
                        .step_by(BLOCK)
                        .map(|first| BLOCK.min(period - first))
                        .collect()
                };
                let mut output = vec![0.0; period * channels];
                for repeat in 0..2 {
                    if capture {
                        mixer.render_capture_block(&mut output);
                    } else {
                        mixer.render(&mut output, channels);
                    }
                    let mut first = 0;
                    for &frames in &segments {
                        for frame in 0..frames {
                            for channel in 0..channels {
                                let baseline = if repeat == 0 && first + frame < 32 {
                                    -0.03125
                                } else {
                                    0.21875
                                };
                                let expected = baseline
                                    - if frame == 74 && channel % 2 == 0 {
                                        0.25
                                    } else {
                                        0.0
                                    };
                                assert!(
                                    (output[(first + frame) * channels + channel] - expected).abs()
                                        < 1e-6,
                                    "period {period}, mode {mode}, capture {capture}, repeat {repeat}, frame {}, channel {channel}: {} != {expected}",
                                    first + frame,
                                    output[(first + frame) * channels + channel]
                                );
                            }
                        }
                        first += frames;
                    }
                }
                let expected: Vec<_> = (0..2)
                    .flat_map(|_| {
                        segments
                            .iter()
                            .flat_map(|&frames| (0..3).map(move |script| (script, frames as i32)))
                    })
                    .collect();
                CALLS.with(|calls| assert_eq!(*calls.borrow(), expected));
            }
        }
    }
}

/// The last output frame of a playing constant clip once the voice ramps are over.
fn settled(config: MixerConfig, clip: Clip, f: impl FnOnce(&mut SourceParams)) -> Vec<f32> {
    let channels = config.output_channels();
    let mut m = Mixer::new(config);
    m.add_clip(1, clip);
    source_with(&mut m, 7, 1, f);
    play(&mut m, 7, command::PLAY, 0.0);
    let mut out = vec![0.0; 2048 * channels];
    m.render(&mut out, channels);
    out[out.len() - channels..].to_vec()
}

#[test]
fn mono_output_mixes_each_source_into_one_lane_before_the_graph() {
    let mono = MixerConfig {
        speaker_mode: 1,
        ..MixerConfig::default()
    };
    let stereo_clip = || Clip::new(2, 48000, [0.5, 0.25].repeat(4096));
    let mono_clip = || Clip::new(1, 48000, vec![0.5; 4096]);
    let measured = |pan: f32, volume: f32| {
        move |p: &mut SourceParams| {
            p.flags |= source_flags::SPATIAL_STEREO;
            p.pan_stereo = pan;
            p.volume = volume;
        }
    };
    // Stereo clips: 0.707 per channel of the panned pair, not the 1/2 of a final downmix.
    assert_eq!(
        settled(mono, stereo_clip(), measured(0.0, 1.0)),
        [0.707 * 0.5 + 0.707 * 0.25]
    );
    assert_eq!(
        settled(mono, stereo_clip(), measured(-0.5, 1.0)),
        [0.707 * 0.5 + 0.707 * 0.5 * 0.25]
    );
    // Mono clips keep their level whatever the 2D pan, and scale linearly with volume.
    for pan in [-1.0, -0.5, 0.0, 0.5, 1.0] {
        for volume in [1.0, 0.5] {
            let level = settled(mono, mono_clip(), measured(pan, volume))[0];
            assert!(
                (level - 0.5 * volume).abs() <= 1e-7,
                "{pan} {volume}: {level}"
            );
            // The unmeasured spatial path pans mono clips by equal power: the same length.
            let level = settled(mono, mono_clip(), |p| {
                p.pan_stereo = pan;
                p.volume = volume;
            })[0];
            assert!(
                (level - 0.5 * volume).abs() <= 1e-6,
                "{pan} {volume}: {level}"
            );
        }
    }
    // Stereo output is unchanged.
    assert_eq!(
        settled(MixerConfig::default(), stereo_clip(), measured(0.0, 1.0)),
        [0.5, 0.25]
    );
}

#[test]
fn multichannel_outputs_carry_the_front_pair_and_silent_channels() {
    for (mode, channels) in [(3, 4), (4, 5), (5, 6), (6, 8)] {
        let config = MixerConfig {
            speaker_mode: mode,
            ..MixerConfig::default()
        };
        assert_eq!(config.output_channels(), channels);
        let frame = settled(
            config,
            Clip::new(2, 48000, [0.5, 0.25].repeat(4096)),
            |_| {},
        );
        let mut expected = vec![0.0; channels];
        expected[..2].copy_from_slice(&[0.5, 0.25]);
        assert_eq!(frame, expected, "mode {mode}");
    }
}

#[test]
fn audio_renderer_buffers_and_group_sinks_use_the_output_layout() {
    for (mode, channels) in [(1, 1), (2, 2), (3, 4), (5, 6), (6, 8)] {
        let config = MixerConfig {
            speaker_mode: mode,
            ..MixerConfig::default()
        };
        let mut m = Mixer::new(config);
        let mut group = filter_group(3, 0, "Attenuation");
        group.mixer = 3;
        group.effects[0].gain = 1.0;
        m.configure_group(group).unwrap();
        m.add_clip(1, Clip::new(2, 48000, [0.5, 0.25].repeat(8192)));
        source_with(&mut m, 7, 1, |p| {
            p.group = 3;
            p.flags |= source_flags::SPATIAL_STEREO;
        });
        play(&mut m, 7, command::PLAY, 0.0);
        m.update_suspension();
        // One whole DSP buffer plus a partial one, which stays untouched.
        let length = (1024 + 100) * channels;
        let output = m
            .capture(
                length,
                vec![capture::SinkRequest {
                    handle: 3,
                    length,
                    exclude_from_mix: false,
                }],
            )
            .unwrap();
        assert_eq!(output.samples.len(), 1024 * channels, "mode {mode}");
        assert_eq!(
            output.sinks[0].samples.len(),
            1024 * channels,
            "mode {mode}"
        );
        let front = if mode == 1 {
            vec![0.707 * 0.5 + 0.707 * 0.25]
        } else {
            vec![0.5, 0.25]
        };
        let last = &output.sinks[0].samples[1023 * channels..];
        assert_eq!(&last[..front.len()], &front[..], "mode {mode}");
        assert!(last[front.len()..].iter().all(|v| *v == 0.0), "mode {mode}");
        let device = &output.samples[1023 * channels..];
        let pcm: Vec<f32> = front.iter().map(|v| capture::pcm16(*v)).collect();
        assert_eq!(&device[..front.len()], &pcm[..], "mode {mode}");
    }
}

#[test]
fn muted_sibling_does_not_keep_a_quiet_mixer_awake() {
    let mut m = Mixer::new(MixerConfig::default());
    let mut echo = filter_group(3, 4, "Echo");
    echo.mixer = 4;
    echo.effects[0].delay = 5000.0;
    m.configure_group(echo).unwrap();
    let mut master = filter_group(4, 0, "Attenuation");
    master.mixer = 4;
    master.enable_suspend = true;
    master.suspend_threshold = 0.0001;
    master.effects[0].gain = 1.0;
    m.configure_group(master).unwrap();
    let mut muted = filter_group(5, 4, "Attenuation");
    muted.mixer = 4;
    muted.muted = true;
    muted.effects[0].gain = 1.0;
    m.configure_group(muted).unwrap();
    let mut input = vec![0.0; 4096 * 2];
    input[2048 * 2] = 0.25;
    input[3072 * 2 + 1] = -0.125;
    m.add_clip(1, Clip::new(2, 48000, input));
    m.add_clip(2, Clip::new(2, 48000, vec![0.01; 2048]));
    source_with(&mut m, 7, 1, |p| p.group = 3);
    source_with(&mut m, 8, 2, |p| {
        p.group = 5;
        p.flags = source_flags::LOOP;
    });
    play(&mut m, 7, command::PLAY, 0.0);
    play(&mut m, 8, command::PLAY, 0.0);
    for _ in 0..70 {
        m.update_suspension();
        m.advance(1024);
    }
    assert!(m.group_nodes[&4].suspended);
    assert_eq!(m.group_nodes[&3].rendered, 50 * 1024);
    assert_eq!(m.source_state(8).main, voice_state::PLAYING);
    assert_eq!(m.source_state(8).is_virtual, 0);
    assert_eq!(m.source_state(7).is_virtual, 1);
}

#[test]
fn remote_sized_packets_observe_each_dsp_rms_window() {
    fn prepared() -> Mixer {
        let mut mixer = Mixer::new(MixerConfig::default());
        let mut root = filter_group(3, 0, "Echo");
        root.mixer = 3;
        root.enable_suspend = true;
        root.suspend_threshold = 0.01;
        root.effects[0].delay = 100.0;
        root.effects[0].decay = 1.0;
        mixer.configure_group(root).unwrap();
        let mut input = vec![0.0; (1024 + 4800) * 2];
        input[1024 * 2..].fill(0.00999);
        mixer.add_clip(1, Clip::new(2, 48000, input));
        source_with(&mut mixer, 7, 1, |p| p.group = 3);
        play(&mut mixer, 7, command::PLAY, 0.0);
        mixer.update_suspension();
        mixer.render(&mut vec![0.0; 6144 * 2], 2);
        assert!(mixer.sources[&7].main.is_none());
        mixer
    }
    let mut dsp = prepared();
    let mut remote = prepared();
    for (mixer, packet) in [(&mut dsp, 1024), (&mut remote, 480)] {
        for _ in 0..(61440 / packet) {
            mixer.update_suspension();
            mixer.render(&mut vec![0.0; packet * 2], 2);
        }
        assert!(mixer.group_nodes[&3].suspended, "packet={packet}");
    }
    assert_eq!(
        dsp.group_nodes[&3].last_active,
        remote.group_nodes[&3].last_active
    );
}

#[test]
fn scripts_receive_the_output_layout_channels() {
    use std::cell::Cell;
    thread_local! {
        static GENERATED: Cell<i32> = const { Cell::new(0) };
        static HEARD: Cell<i32> = const { Cell::new(0) };
    }
    // A clipless generator writes 0.25/-0.125 on its first two channels; the listener
    // writes 0.125 into channel 4 when the layout has one.
    extern "C" fn script(kind: i32, _: u64, data: *mut f32, frames: i32, channels: i32, _: i64) {
        let data = unsafe { std::slice::from_raw_parts_mut(data, (frames * channels) as usize) };
        let channels = channels as usize;
        if kind == callback::SOURCE_FILTER {
            GENERATED.with(|c| c.set(channels as i32));
            for frame in data.chunks_exact_mut(channels) {
                frame[0] += 0.25;
                if channels > 1 {
                    frame[1] -= 0.125;
                }
            }
        } else if kind == callback::LISTENER_FILTER {
            HEARD.with(|c| c.set(channels as i32));
            if channels > 4 {
                for frame in data.chunks_exact_mut(channels) {
                    frame[4] += 0.125;
                }
            }
        }
    }
    for (mode, channels, front) in [
        (speaker_mode::MONO, 1, vec![0.25]),
        (speaker_mode::STEREO, 2, vec![0.25, -0.125]),
        (speaker_mode::MODE_5POINT1, 6, vec![0.25, -0.125]),
    ] {
        let mut m = Mixer::new(MixerConfig {
            speaker_mode: mode,
            ..MixerConfig::default()
        });
        m.set_callback(Some(script));
        m.listener_filter = true;
        source_with(&mut m, 7, 0, |p| p.flags = source_flags::FILTER);
        play(&mut m, 7, command::PLAY, 0.0);
        let output = m.capture(4096 * channels, Vec::new()).unwrap();
        assert_eq!(GENERATED.with(Cell::get), channels as i32, "mode {mode}");
        assert_eq!(HEARD.with(Cell::get), channels as i32, "mode {mode}");
        let last = &output.samples[output.samples.len() - channels..];
        let mut expected = vec![0.0; channels];
        expected[..front.len()].copy_from_slice(&front);
        if channels > 4 {
            expected[4] = 0.125;
        }
        let expected: Vec<f32> = expected.into_iter().map(capture::pcm16).collect();
        assert_eq!(last, &expected[..], "mode {mode}");
    }
}

#[test]
fn extra_channels_run_through_their_groups() {
    // A mono 2D clip in 5.1 reaches LFE at unity; the group's attenuation applies to it
    // through the lane's own effect instance, and the group sink holds all six channels.
    let config = MixerConfig {
        speaker_mode: speaker_mode::MODE_5POINT1,
        ..MixerConfig::default()
    };
    let mut m = Mixer::new(config);
    let mut group = filter_group(3, 0, "Attenuation");
    group.mixer = 3;
    group.effects[0].gain = 0.5;
    m.configure_group(group).unwrap();
    assert_eq!(m.group_nodes[&3].lanes.len(), 2);
    m.add_clip(1, Clip::new(1, 48000, vec![0.5; 8192]));
    source_with(&mut m, 7, 1, |p| {
        p.group = 3;
        p.flags |= source_flags::SPATIAL_STEREO;
    });
    play(&mut m, 7, command::PLAY, 0.0);
    m.update_suspension();
    let length = 2048 * 6;
    let output = m
        .capture(
            length,
            vec![capture::SinkRequest {
                handle: 3,
                length,
                exclude_from_mix: false,
            }],
        )
        .unwrap();
    let sink = &output.sinks[0].samples[length - 6..];
    let front = 0.5f32.sqrt() * 0.5 * 0.5;
    assert!(
        (sink[0] - front).abs() < 1e-6 && (sink[1] - front).abs() < 1e-6,
        "{sink:?}"
    );
    assert_eq!(sink[3], 0.25, "{sink:?}");
    assert_eq!([sink[2], sink[4], sink[5]], [0.0; 3]);
    let device = &output.samples[length - 6..];
    assert_eq!(device[3], capture::pcm16(0.25));
}

#[test]
fn first_script_renders_after_play_allocate_nothing() {
    extern "C" fn script(kind: i32, _: u64, data: *mut f32, frames: i32, channels: i32, _: i64) {
        if kind == callback::SOURCE_FILTER {
            let data =
                unsafe { std::slice::from_raw_parts_mut(data, (frames * channels) as usize) };
            data.iter_mut().for_each(|v| *v += 0.125);
        }
    }
    for mode in [
        speaker_mode::STEREO,
        speaker_mode::MONO,
        speaker_mode::MODE_5POINT1,
    ] {
        let mut m = Mixer::new(MixerConfig {
            speaker_mode: mode,
            ..MixerConfig::default()
        });
        m.set_callback(Some(script));
        m.add_clip(1, Clip::new(2, 48000, vec![0.25; 8192 * 2]));
        // A clipless generator and a clip source with a script.
        source_with(&mut m, 7, 0, |p| p.flags = source_flags::FILTER);
        source_with(&mut m, 8, 1, |p| p.flags = source_flags::FILTER);
        let channels = m.config.output_channels();
        let mut out = vec![0.0; 2048 * channels];
        for round in 0..2 {
            play(&mut m, 7, command::PLAY, 0.0);
            play(&mut m, 8, command::PLAY, 0.0);
            crate::tests::allocations::start();
            m.render(&mut out, channels);
            let allocations = crate::tests::allocations::finish();
            assert_eq!(allocations, 0, "mode {mode}, round {round}");
            assert!(out.iter().any(|v| *v != 0.0));
            play(&mut m, 7, command::STOP, 0.0);
            play(&mut m, 8, command::STOP, 0.0);
        }
    }
}

#[test]
fn narrower_layouts_leave_the_other_device_channels_silent() {
    let mut m = Mixer::new(MixerConfig {
        speaker_mode: speaker_mode::MODE_7POINT1,
        ..MixerConfig::default()
    });
    m.add_clip(1, Clip::new(1, 48000, vec![0.5; 48000]));
    source_with(&mut m, 7, 1, |p| {
        p.flags |= source_flags::SPATIAL_STEREO | source_flags::LOOP;
        p.spatial_blend = 1.0;
        p.position = Vector3 {
            x: -2.0,
            y: 0.0,
            z: 0.0,
        };
    });
    play(&mut m, 7, command::PLAY, 0.0);
    let mut out = vec![0.0; 1024 * 8];
    m.render(&mut out, 8);
    assert!(
        out[out.len() - 8..][6] != 0.0,
        "{:?}",
        &out[out.len() - 8..]
    );
    m.reconfigure(MixerConfig {
        speaker_mode: speaker_mode::QUAD,
        ..m.config
    })
    .unwrap();
    // An eight-channel device playing quad: channels 4..8 stay silent.
    m.render(&mut out, 8);
    assert!(
        out.chunks_exact(8)
            .all(|frame| frame[4..].iter().all(|v| *v == 0.0))
    );
}

#[test]
fn linked_effects_apply_one_gain_to_every_channel() {
    // A mono 2D clip in 5.1: front pair at sqrt(1/2), LFE at unity. A compressor over
    // the group keeps that ratio because one gain serves every channel.
    let mut m = Mixer::new(MixerConfig {
        speaker_mode: speaker_mode::MODE_5POINT1,
        ..MixerConfig::default()
    });
    let mut group = filter_group(3, 0, "Compressor");
    group.mixer = 3;
    group.effects[0].compressor = Some(super::super::compressor::CompressorSpec {
        threshold: -30.0,
        attack: 1.0,
        release: 50.0,
        makeup_gain: 0.0,
    });
    m.configure_group(group).unwrap();
    m.add_clip(1, Clip::new(1, 48000, vec![0.5; 48000]));
    source_with(&mut m, 7, 1, |p| {
        p.group = 3;
        p.flags |= source_flags::SPATIAL_STEREO;
    });
    play(&mut m, 7, command::PLAY, 0.0);
    m.update_suspension();
    let mut out = vec![0.0; 4096 * 6];
    m.render(&mut out, 6);
    let frame = &out[out.len() - 6..];
    assert!(frame[3] < 0.25, "compressed: {frame:?}");
    assert!(
        (frame[0] / frame[3] - 0.5f32.sqrt()).abs() < 1e-5,
        "{frame:?}"
    );
}

#[test]
fn duck_volume_detects_a_sidechain_on_any_channel() {
    // Quad: the music (a mono 2D clip) is on the front pair only; the voice (a 3D source
    // behind the listener) reaches the rear pair only and feeds the duck through a send.
    fn group(handle: u64, parent: u64, muted: bool, effects: serde_json::Value) -> GroupSpec {
        serde_json::from_value(serde_json::json!({ "handle": handle, "parent": parent,
            "mixer": 1, "muted": muted, "bypass": false, "effects": effects }))
        .unwrap()
    }
    let render = |voice: bool| {
        let mut m = Mixer::new(MixerConfig {
            speaker_mode: speaker_mode::QUAD,
            ..MixerConfig::default()
        });
        m.configure_group(group(
            1,
            0,
            false,
            serde_json::json!([
            { "id": "duck", "kind": "Duck Volume", "duck": { "threshold": -40.0,
              "ratio": 4.0, "attackTime": 0.0, "releaseTime": 0.0, "makeupGain": 0.0,
              "knee": 0.0, "sidechainMix": 1.0 } }]),
        ))
        .unwrap();
        m.configure_group(group(
            2,
            1,
            true,
            serde_json::json!([
            { "id": "send", "kind": "Send", "sendTarget": "duck", "sendLevel": 1.0 }]),
        ))
        .unwrap();
        m.add_clip(1, Clip::new(1, 48000, vec![0.25; 48000]));
        source_with(&mut m, 7, 1, |p| {
            p.group = 1;
            p.flags |= source_flags::SPATIAL_STEREO;
        });
        play(&mut m, 7, command::PLAY, 0.0);
        if voice {
            source_with(&mut m, 8, 1, |p| {
                p.group = 2;
                p.flags |= source_flags::SPATIAL_STEREO;
                p.spatial_blend = 1.0;
                p.position = Vector3 {
                    x: 0.0,
                    y: 0.0,
                    z: -2.0,
                };
            });
            play(&mut m, 8, command::PLAY, 0.0);
        }
        m.update_suspension();
        let mut out = vec![0.0; 8192 * 4];
        m.render(&mut out, 4);
        out[out.len() - 4..].to_vec()
    };
    let (quiet, ducked) = (render(false), render(true));
    assert!(ducked[0] < quiet[0] * 0.5, "{quiet:?} {ducked:?}");
    assert_eq!(ducked[0], ducked[1]);
    assert_eq!(&ducked[2..], &[0.0, 0.0]);
}

#[test]
fn fold_returns_layout_frames_to_the_two_lanes() {
    let mut stereo = [0.0; 4];
    fold(&[0.5, -0.25], &mut stereo, None);
    assert_eq!(stereo, [0.5, 0.5, -0.25, -0.25]);
    fold(
        &[0.5, -0.25, 1.0, 1.0, 0.125, 0.25, 1.0, 1.0],
        &mut stereo,
        None,
    );
    assert_eq!(stereo, [0.5, -0.25, 0.125, 0.25]);
}

#[test]
fn clipless_generator_keeps_or_wakes_its_mixer_after_silence() {
    use std::cell::Cell;
    thread_local! { static TONE: Cell<bool> = const { Cell::new(false) }; }
    extern "C" fn generator(kind: i32, _: u64, data: *mut f32, frames: i32, channels: i32, _: i64) {
        if kind != callback::SOURCE_FILTER {
            return;
        }
        let output = unsafe { std::slice::from_raw_parts_mut(data, (frames * channels) as usize) };
        output.fill(TONE.with(|tone| if tone.get() { 0.125 } else { 0.0 }));
    }
    for attach in [0, 80] {
        TONE.with(|tone| tone.set(false));
        let mut mixer = Mixer::new(MixerConfig::default());
        let mut root = filter_group(3, 0, "Attenuation");
        root.mixer = 3;
        root.enable_suspend = true;
        root.suspend_threshold = 0.0001;
        root.effects[0].gain = 1.0;
        mixer.configure_group(root).unwrap();
        mixer.set_callback(Some(generator));
        let mut output = vec![0.0; 2048];
        for block in 0..84 {
            if block == attach {
                if attach > 0 {
                    assert!(mixer.group_nodes[&3].suspended);
                }
                source_with(&mut mixer, 7, 0, |p| {
                    p.group = 3;
                    p.flags = source_flags::FILTER;
                });
                play(&mut mixer, 7, command::PLAY, 0.0);
            }
            if block == 82 {
                TONE.with(|tone| tone.set(true));
            }
            mixer.update_suspension();
            mixer.render(&mut output, 2);
            if block >= attach {
                assert!(!mixer.group_nodes[&3].suspended);
            }
            assert!(
                output
                    .iter()
                    .all(|sample| *sample == if block < 83 { 0.0 } else { 0.125 })
            );
        }
    }
}

#[test]
fn clipless_lifecycle_matches_every_native_callback_state_and_sink_sample() {
    use std::cell::RefCell;
    #[derive(Default)]
    struct Trace {
        amplitude: f32,
        calls: u32,
        listener: u32,
        length: usize,
        generated: f32,
        first: f32,
        last: f32,
    }
    thread_local! { static TRACE: RefCell<Trace> = RefCell::new(Trace::default()); }
    extern "C" fn callback(kind: i32, _: u64, data: *mut f32, frames: i32, channels: i32, _: i64) {
        let values = unsafe { std::slice::from_raw_parts_mut(data, (frames * channels) as usize) };
        TRACE.with(|trace| {
            let mut t = trace.borrow_mut();
            if kind == callback::SOURCE_FILTER {
                t.calls += 1;
                t.length = values.len();
                t.generated = t.amplitude;
                values.fill(t.amplitude);
            } else if kind == callback::LISTENER_FILTER {
                t.listener += 1;
                t.first = values[0];
                t.last = values[values.len() - 1];
            }
        });
    }
    let reference = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/projects/audiogeneratorlifecycle/Reference/unity-6000.0.71f1");
    // Keep the regression self-contained without adding a decompression dependency.
    let unpack = |key: &str| -> Vec<f32> {
        let result = std::process::Command::new("python3")
            .args([
                "-c",
                "import gzip,sys;sys.stdout.buffer.write(gzip.open(sys.argv[1],'rb').read())",
            ])
            .arg(reference.join(format!("{key}.f32.gz")))
            .output()
            .unwrap();
        assert!(result.status.success());
        result
            .stdout
            .chunks_exact(4)
            .map(|b| f32::from_le_bytes(b.try_into().unwrap()))
            .collect()
    };
    let expected_output = unpack("output");
    let expected_sink = unpack("master");
    let expected_trace = unpack("trace");
    let mut m = Mixer::new(MixerConfig::default());
    m.defer_voice_submission = true;
    let mut group = filter_group(3, 0, "Attenuation");
    group.mixer = 3;
    group.effects[0].gain = 1.0;
    m.configure_group(group).unwrap();
    m.listener_filter = true;
    m.set_callback(Some(callback));
    source_with(&mut m, 7, 0, |p| {
        p.group = 3;
        p.flags = source_flags::FILTER;
    });
    TRACE.with(|trace| {
        *trace.borrow_mut() = Trace {
            amplitude: 0.0625,
            ..Default::default()
        }
    });
    for step in 0..23 {
        if matches!(step, 0 | 1 | 2 | 5 | 12 | 15 | 18 | 21) {
            m.update_suspension();
        }
        let command = match step {
            3 | 20 => Some(command::PLAY),
            11 => Some(command::PAUSE),
            14 => Some(command::UNPAUSE),
            17 => Some(command::STOP),
            _ => None,
        };
        if let Some(command) = command {
            play(&mut m, 7, command, 0.0);
        }
        if step == 8 {
            TRACE.with(|trace| trace.borrow_mut().amplitude = 0.125);
        }
        if step == 20 {
            TRACE.with(|trace| trace.borrow_mut().amplitude = 0.25);
        }
        let before = TRACE.with(|trace| {
            let t = trace.borrow();
            (t.calls, t.listener)
        });
        let output = m
            .capture(
                2048,
                vec![capture::SinkRequest {
                    handle: 3,
                    length: 2048,
                    exclude_from_mix: false,
                }],
            )
            .unwrap();
        let state = m.source_state(7);
        let observed = TRACE.with(|trace| {
            let t = trace.borrow();
            [
                (t.calls - before.0) as f32,
                (t.listener - before.1) as f32,
                (state.main == voice_state::PLAYING) as u8 as f32,
                state.is_virtual as f32,
                state.position as f32,
                t.length as f32,
                t.generated,
                t.first,
                t.last,
            ]
        });
        assert_eq!(
            &observed,
            &expected_trace[step * 9..(step + 1) * 9],
            "trace step={step}"
        );
        assert_eq!(
            output.samples,
            expected_output[step * 2048..(step + 1) * 2048],
            "output step={step}"
        );
        let mut sink = vec![-3.0; 2048];
        sink[..output.sinks[0].samples.len()].copy_from_slice(&output.sinks[0].samples);
        assert_eq!(
            sink,
            expected_sink[step * 2048..(step + 1) * 2048],
            "sink step={step}"
        );
    }
}

#[test]
fn source_filter_routes_match_complete_native_one_shots_and_scheduled_windows() {
    use std::cell::RefCell;
    #[derive(Default)]
    struct Trace {
        input: Vec<f32>,
        emitted: Vec<f32>,
        lengths: Vec<usize>,
    }
    thread_local! { static TRACE: RefCell<Trace> = RefCell::new(Trace::default()); }
    extern "C" fn filter(kind: i32, _: u64, data: *mut f32, frames: i32, channels: i32, _: i64) {
        if kind != callback::SOURCE_FILTER {
            return;
        }
        let values = unsafe { std::slice::from_raw_parts_mut(data, (frames * channels) as usize) };
        TRACE.with(|trace| {
            let mut trace = trace.borrow_mut();
            trace.input.extend_from_slice(values);
            trace.lengths.push(values.len());
            for value in values.iter_mut() {
                *value = *value * 0.5 + 0.0625;
            }
            trace.emitted.extend_from_slice(values);
        });
    }
    let reference = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/projects/audiogeneratorboundaries/Reference/unity-6000.0.71f1");
    let unpack = |key: &str| -> Vec<f32> {
        let result = std::process::Command::new("python3")
            .args([
                "-c",
                "import gzip,sys;sys.stdout.buffer.write(gzip.open(sys.argv[1],'rb').read())",
            ])
            .arg(reference.join(format!("{key}.f32.gz")))
            .output()
            .unwrap();
        assert!(result.status.success());
        result
            .stdout
            .chunks_exact(4)
            .map(|b| f32::from_le_bytes(b.try_into().unwrap()))
            .collect()
    };
    let metadata: serde_json::Value =
        serde_json::from_slice(&std::fs::read(reference.join("capture.json")).unwrap()).unwrap();
    for key in [
        "idle",
        "shotPlain",
        "shotFilter",
        "generator",
        "generatorShot",
        "startInside",
        "endInside",
        "windowInside",
        "startClipInside",
        "endClipInside",
        "windowClipInside",
    ] {
        TRACE.with(|trace| *trace.borrow_mut() = Trace::default());
        let mut m = Mixer::new(MixerConfig::default());
        let mut master = filter_group(3, 0, "Attenuation");
        master.mixer = 3;
        master.effects[0].gain = 1.0;
        let mut child = filter_group(4, 3, "Attenuation");
        child.mixer = 3;
        child.effects[0].gain = 1.0;
        m.configure_group(master).unwrap();
        m.configure_group(child).unwrap();
        m.set_callback(Some(filter));
        let pcm: Vec<f32> = (0..4096).flat_map(|_| [0.125, -0.25]).collect();
        m.add_clip(1, Clip::new(2, 48000, pcm));
        let backed = key.contains("Clip");
        source_with(&mut m, 7, if backed { 1 } else { 0 }, |p| {
            p.group = 4;
            if key != "shotPlain" {
                p.flags = source_flags::FILTER;
            }
        });
        assert_eq!(
            m.source_state(7).is_virtual != 0,
            metadata[format!("{key}.events")][0]["virtual"]
                .as_bool()
                .unwrap(),
            "initial virtual state {key}"
        );
        if key.ends_with("Inside") {
            let (start, end) = if key.starts_with("start") {
                (8265.25, 12288.75)
            } else if key.starts_with("end") {
                (8192.25, 10425.75)
            } else {
                (8265.25, 8377.75)
            };
            play(&mut m, 7, command::PLAY, start / 48000.0);
            play(&mut m, 7, command::SET_SCHEDULED_END, end / 48000.0);
        } else {
            if key.starts_with("generator") {
                play(&mut m, 7, command::PLAY, 0.0);
            }
            if matches!(key, "shotPlain" | "shotFilter" | "generatorShot") {
                m.command(
                    7,
                    &AudioSourceCommand {
                        kind: command::PLAY_ONE_SHOT,
                        clip: 1,
                        volume_scale: 1.0,
                        ..Default::default()
                    },
                );
            }
        }
        let check_state = |m: &Mixer, phase: &str, block: i64| {
            let event = metadata[format!("{key}.events")]
                .as_array()
                .unwrap()
                .iter()
                .find(|e| e["phase"] == phase && e["block"] == block)
                .unwrap();
            let state = m.source_state(7);
            assert_eq!(
                state.main == voice_state::PLAYING
                    || state.main == voice_state::SCHEDULED
                    || state.one_shots > 0,
                event["playing"].as_bool().unwrap(),
                "playing {key} {phase} {block}"
            );
            assert_eq!(
                state.is_virtual != 0,
                event["virtual"].as_bool().unwrap(),
                "virtual {key} {phase} {block}"
            );
            assert_eq!(
                state.position as i64,
                event["timeSamples"].as_i64().unwrap(),
                "position {key} {phase} {block}"
            );
        };
        let mut pcm = Vec::new();
        let mut sinks = [Vec::new(), Vec::new()];
        for block in 0..if key.ends_with("Inside") { 88 } else { 12 } {
            m.update_suspension();
            check_state(&m, "beforeRender", block);
            let result = m
                .capture(
                    2048,
                    [3, 4]
                        .into_iter()
                        .map(|handle| capture::SinkRequest {
                            handle,
                            length: 2048,
                            exclude_from_mix: false,
                        })
                        .collect(),
                )
                .unwrap();
            check_state(&m, "afterRender", block);
            pcm.extend(result.samples);
            for (dest, sink) in sinks.iter_mut().zip(result.sinks) {
                let mut block = vec![-3.0; 2048];
                block[..sink.samples.len()].copy_from_slice(&sink.samples);
                dest.extend(block);
            }
        }
        let check = |actual: &[f32], suffix: &str| {
            let expected = unpack(&format!("{key}.{suffix}"));
            assert_eq!(actual.len(), expected.len(), "length {key}.{suffix}");
            for (i, (a, b)) in actual.iter().zip(expected).enumerate() {
                assert_eq!(*a, b, "{key}.{suffix} sample {i}");
            }
        };
        check(&pcm, "output");
        for (i, suffix) in ["master", "child"].into_iter().enumerate() {
            check(&sinks[i], suffix);
        }
        TRACE.with(|trace| {
            let trace = trace.borrow();
            assert!(
                trace.lengths.iter().all(|n| *n == 2048),
                "callback dimensions {key}"
            );
            check(&trace.input, "input");
            check(&trace.emitted, "emitted");
        });
        if key.ends_with("Inside") {
            assert_eq!(
                m.source_state(7).main == voice_state::PLAYING,
                !backed,
                "completion {key}"
            );
        }
    }
}

#[test]
fn generator_accumulates_independent_one_shots_without_changing_their_gain() {
    use std::cell::Cell;
    thread_local! { static INPUT_ZERO: Cell<bool> = const { Cell::new(true) }; }
    extern "C" fn generate(kind: i32, _: u64, data: *mut f32, frames: i32, channels: i32, _: i64) {
        if kind != callback::SOURCE_FILTER {
            return;
        }
        let pcm = unsafe { std::slice::from_raw_parts_mut(data, (frames * channels) as usize) };
        INPUT_ZERO.with(|zero| zero.set(zero.get() && pcm.iter().all(|x| *x == 0.0)));
        for (i, value) in pcm.iter_mut().enumerate() {
            *value = (i % 17) as f32 / 128.0;
        }
    }
    let render = |generator: bool, shots: bool| {
        let mut m = Mixer::new(MixerConfig {
            buffer_size: 512,
            ..Default::default()
        });
        m.set_callback(Some(generate));
        source_with(&mut m, 7, 0, |p| {
            if generator {
                p.flags = source_flags::FILTER;
            }
        });
        m.add_clip(
            1,
            Clip::new(
                2,
                48000,
                (0..3500).map(|i| (i % 31) as f32 / 64.0).collect(),
            ),
        );
        if generator {
            play(&mut m, 7, command::PLAY, 0.0);
        }
        if shots {
            for scale in [0.375, 0.8125] {
                m.command(
                    7,
                    &AudioSourceCommand {
                        kind: command::PLAY_ONE_SHOT,
                        clip: 1,
                        volume_scale: scale,
                        ..Default::default()
                    },
                );
            }
        }
        let mut out = vec![0.0; 4096];
        // Cross callback boundaries using device-sized packets.
        for chunk in out.chunks_mut(480 * 2) {
            m.render(chunk, 2);
        }
        out
    };
    INPUT_ZERO.with(|zero| zero.set(true));
    let generated = render(true, false);
    let shots = render(false, true);
    let combined = render(true, true);
    for ((g, s), actual) in generated.iter().zip(shots).zip(combined) {
        assert!((actual - (g + s)).abs() < 1e-6);
    }
    INPUT_ZERO.with(|zero| assert!(zero.get()));
}

#[test]
fn component_play_distinguishes_pending_restart_from_active_replay() {
    let mut m = Mixer::new(MixerConfig::default());
    m.defer_voice_submission = true;
    m.add_clip(1, Clip::new(2, 48000, vec![0.125; 4096 * 2]));
    source_with(&mut m, 7, 1, |_| {});
    let mut output = vec![0.0; 2048];
    play(&mut m, 7, command::PLAY, 0.0);
    m.render(&mut output, 2);
    assert_eq!(m.source_state(7).position, 0.0);
    play(&mut m, 7, command::PLAY, 0.0);
    m.render(&mut output, 2);
    assert_eq!(m.source_state(7).position, 1024.0);
    m.update_suspension();
    play(&mut m, 7, command::PLAY, 0.0);
    m.render(&mut output, 2);
    assert_eq!(m.source_state(7).position, 0.0);
    assert!(output.iter().all(|x| *x == 0.0));
    play(&mut m, 7, command::STOP, 0.0);
    play(&mut m, 7, command::PLAY, 0.0);
    m.render(&mut output, 2);
    assert_eq!(m.source_state(7).position, 0.0);
    m.update_suspension();
    m.render(&mut output, 2);
    assert_eq!(m.source_state(7).position, 1024.0);
}

#[test]
fn suspension_uses_dsp_time_at_updates_and_preserves_delay_and_sink_storage() {
    let mut m = Mixer::new(MixerConfig::default());
    let mut group = filter_group(3, 4, "Echo");
    group.mixer = 4;
    group.effects[0].delay = 5000.0;
    m.configure_group(group).unwrap();
    m.configure_group(
        serde_json::from_value(serde_json::json!({
            "handle": 4, "parent": 0, "mixer": 4, "enableSuspend": true,
            "suspendThreshold": 0.0001, "muted": false, "bypass": false, "effects": []
        }))
        .unwrap(),
    )
    .unwrap();
    let mut input = vec![0.0; 4096 * 2];
    input[2048 * 2] = 0.25;
    input[3072 * 2 + 1] = -0.125;
    m.add_clip(1, Clip::new(2, 48000, input));
    source_with(&mut m, 7, 1, |p| p.group = 3);
    play(&mut m, 7, command::PLAY, 0.0);
    let mut block = vec![0.0; 2048];
    for _ in 0..384 {
        m.update_suspension();
        m.render(&mut block, 2);
    }
    assert!(m.group_nodes[&4].suspended);
    // The complete Native wake_hold capture freezes after 50 DSP buffers at 48 kHz.
    assert_eq!(m.group_nodes[&3].rendered, 50 * 1024);
    let captured = m
        .capture(
            2048,
            vec![capture::SinkRequest {
                handle: 4,
                length: 2048,
                exclude_from_mix: false,
            }],
        )
        .unwrap();
    assert!(captured.sinks[0].samples.is_empty());
    assert!(captured.samples.iter().all(|x| *x == 0.0));
    m.add_clip(2, Clip::new(2, 48000, vec![0.01; 1024 * 2]));
    source_with(&mut m, 8, 2, |p| {
        p.group = 4;
        p.flags = source_flags::LOOP;
    });
    play(&mut m, 8, command::PLAY, 0.0);
    m.render(&mut block, 2);
    assert!(!m.group_nodes[&4].suspended);
    assert_eq!(m.group_nodes[&3].rendered, 51 * 1024);
    // Neither time without rendering nor repeated graph submissions advance the history.
    for _ in 0..160 {
        m.update_suspension();
    }
    assert_eq!(m.group_nodes[&3].rendered, 51 * 1024);
    let configuration = m.config;
    m.reconfigure(configuration).unwrap();
    assert!(!m.group_nodes[&4].suspended);
    assert_eq!(m.group_nodes[&3].rendered, 0);
}

#[test]
fn group_filters_keep_tails_and_state_across_unchanged_parameter_updates() {
    fn run(update: bool) -> Vec<f32> {
        let mut m = Mixer::new(MixerConfig::default());
        m.configure_group(filter_group(3, 4, "Lowpass")).unwrap();
        m.configure_group(filter_group(4, 0, "Highpass")).unwrap();
        let mut input = vec![0.0; 65 * 2];
        input[64 * 2] = 0.25;
        m.add_clip(1, Clip::new(2, 48000, input));
        source_with(&mut m, 7, 1, |p| p.group = 3);
        play(&mut m, 7, command::PLAY, 0.0);
        let mut out = vec![0.0; 512 * 2];
        m.render(&mut out[..256], 2);
        assert_eq!(m.source_state(7).main, voice_state::NONE);
        if update {
            m.configure_group(filter_group(3, 4, "Lowpass")).unwrap();
        }
        m.render(&mut out[256..], 2);
        assert!(out[256..].iter().any(|x| x.abs() > 1e-6));
        assert!(out.chunks_exact(2).all(|f| f[1] == 0.0));
        out
    }
    assert_eq!(run(false), run(true));
}

#[test]
fn routing_units_after_attenuation_fade_the_group_input_even_when_bypassed() {
    for kind in ["Send", "Receive"] {
        for after in [false, true] {
            for bypass in [false, true] {
                let mut m = Mixer::new(MixerConfig::default());
                let attenuation =
                    serde_json::json!({"id": "att", "kind": "Attenuation", "gain": 1.0});
                let route = serde_json::json!({"id": "route", "kind": kind, "bypass": bypass});
                let effects = if after {
                    vec![attenuation, route]
                } else {
                    vec![route, attenuation]
                };
                let spec = serde_json::from_value(
                    serde_json::json!({"handle": 1, "parent": 0, "mixer": 1, "muted": false,
                    "bypass": bypass, "effects": effects}),
                )
                .unwrap();
                m.configure_group(spec).unwrap();
                m.add_clip(1, Clip::new(2, 48000, vec![1.0; 2048]));
                source_with(&mut m, 2, 1, |p| p.group = 1);
                play(&mut m, 2, command::PLAY, 0.0);
                m.update_suspension();
                let mut out = vec![0.0; 2048];
                m.render(&mut out, 2);
                assert_eq!(out[64 * 2], if after { 64.0 / 1024.0 } else { 1.0 });
                assert_eq!(out[1023 * 2], if after { 1023.0 / 1024.0 } else { 1.0 });
            }
        }
    }
}

#[test]
fn measured_group_startup_accumulates_gain_across_render_chunks() {
    for period in [97, 480, 1024] {
        for measured in [false, true] {
            let mut m = Mixer::new(MixerConfig {
                buffer_size: period,
                ..MixerConfig::default()
            });
            let spec = serde_json::from_value(serde_json::json!({
                "handle": 1, "parent": 0, "mixer": 1, "muted": false,
                "bypass": false, "inputFadeFromMixer": measured,
                "effects": [{"id": "att", "kind": "Attenuation", "gain": 1.0},
                    {"id": "send", "kind": "Send", "sendLevel": 0.0}]
            }))
            .unwrap();
            m.configure_group(spec).unwrap();
            let frames = period as usize * 2;
            m.add_clip(1, Clip::new(2, 48000, vec![1.0; frames * 2]));
            source_with(&mut m, 2, 1, |p| p.group = 1);
            play(&mut m, 2, command::PLAY, 0.0);
            m.update_suspension();
            let mut output = vec![0.0; frames * 2];
            for chunk in output.chunks_mut(47 * 2) {
                m.render(chunk, 2);
            }
            let mut gain = 0.0_f32;
            for frame in 0..frames {
                let expected = if frame >= period as usize {
                    1.0
                } else if measured {
                    gain
                } else {
                    frame as f32 / period as f32
                };
                if frame >= 64 {
                    assert_eq!(output[frame * 2], expected, "{period}/{measured}/{frame}");
                    assert_eq!(output[frame * 2 + 1], expected);
                }
                gain += 1.0 / period as f32;
            }
            if period == 480 && measured {
                // This startup value changes the following delay's Q14 input by one step.
                assert_eq!((output[220 * 2] * 0.03662109375 * 16384.0) as i32, 274);
            }
        }
    }
}

#[test]
fn measured_startup_age_does_not_fade_a_group_first_used_after_its_mixer() {
    let mut m = Mixer::new(MixerConfig::default());
    let root = serde_json::from_value(serde_json::json!({"handle": 1, "parent": 0, "mixer": 1,
        "muted": false, "bypass": false, "inputFadeFromMixer": true,
        "effects": [{"id": "master", "kind": "Attenuation", "gain": 1.0}]}))
    .unwrap();
    m.configure_group(root).unwrap();
    m.add_clip(1, Clip::new(2, 48000, vec![0.25; 8192]));
    source_with(&mut m, 2, 1, |p| p.group = 1);
    play(&mut m, 2, command::PLAY, 0.0);
    m.update_suspension();
    let mut out = vec![0.0; 2048];
    m.render(&mut out, 2);
    let late = serde_json::from_value(serde_json::json!({"handle": 3, "parent": 1, "mixer": 1,
        "muted": false, "bypass": false, "inputFadeFromMixer": true,
        "effects": [{"id": "att", "kind": "Attenuation", "gain": 1.0},
            {"id": "send", "kind": "Send", "sendLevel": 0.0}]}))
    .unwrap();
    m.configure_group(late).unwrap();
    m.add_clip(4, Clip::new(2, 48000, vec![0.5; 2048]));
    source_with(&mut m, 5, 4, |p| p.group = 3);
    play(&mut m, 5, command::PLAY, 0.0);
    m.update_suspension();
    m.render(&mut out, 2);
    assert_eq!(out[64 * 2], 0.75);
    assert_eq!(out[512 * 2], 0.75);
}

#[test]
fn sends_reach_a_later_sibling_receive_in_the_same_block_after_the_first_dsp_block() {
    fn group(handle: u64, parent: u64, effects: serde_json::Value) -> GroupSpec {
        serde_json::from_value(serde_json::json!({ "handle": handle, "parent": parent,
            "mixer": 1, "muted": false, "bypass": false, "effects": effects }))
        .unwrap()
    }
    let mut m = Mixer::new(MixerConfig::default());
    m.configure_group(group(
        1,
        0,
        serde_json::json!([{ "id": "a1", "kind": "Attenuation", "gain": 1.0 }]),
    ))
    .unwrap();
    m.configure_group(group(
        3,
        1,
        serde_json::json!([{ "id": "recv", "kind": "Receive" },
        { "id": "a3", "kind": "Attenuation", "gain": 1.0 }]),
    ))
    .unwrap();
    // The sender has the larger handle, so only the send edge puts it first.
    m.configure_group(group(
        5,
        1,
        serde_json::json!([
        { "id": "send", "kind": "Send", "sendTarget": "recv", "sendLevel": 0.5 },
        { "id": "a5", "kind": "Attenuation", "gain": 0.0 }]),
    ))
    .unwrap();
    assert_eq!(m.group_order, vec![5, 3, 1]);
    let mut input = vec![0.0; 4096 * 2];
    input[100 * 2] = 1.0;
    input[2000 * 2] = 1.0;
    m.add_clip(1, Clip::new(2, 48000, input));
    source_with(&mut m, 7, 1, |p| p.group = 5);
    play(&mut m, 7, command::PLAY, 0.0);
    m.update_suspension(); // submits the routed voice
    let mut out = vec![0.0; 4096 * 2];
    m.render(&mut out, 2);
    // Nothing reaches a receive during the mixer's first DSP block.
    assert_eq!(out[100 * 2], 0.0);
    assert_eq!(out[2000 * 2], 0.5);
    assert_eq!(out.iter().filter(|x| **x != 0.0).count(), 1);
    // A sending group registered while the mixer runs reaches its target at once.
    m.configure_group(group(
        6,
        1,
        serde_json::json!([
        { "id": "late", "kind": "Send", "sendTarget": "recv", "sendLevel": 0.25 },
        { "id": "a6", "kind": "Attenuation", "gain": 0.0 }]),
    ))
    .unwrap();
    let mut input = vec![0.0; 1024 * 2];
    input[10 * 2] = 1.0;
    m.add_clip(2, Clip::new(2, 48000, input));
    source_with(&mut m, 8, 2, |p| p.group = 6);
    play(&mut m, 8, command::PLAY, 0.0);
    m.update_suspension();
    let mut late = vec![0.0; 1024 * 2];
    m.render(&mut late, 2);
    assert_eq!(late.iter().filter(|x| **x != 0.0).count(), 1);
    // 0.25 times the voice's 64-frame start fade at frame 10.
    assert!(late.chunks_exact(2).any(|f| (0.03..0.05).contains(&f[0])));
    // A send into its own group, or one closing a loop, is refused and keeps the graph.
    assert!(
        m.configure_group(group(
            3,
            1,
            serde_json::json!([{ "id": "recv", "kind": "Receive" },
        { "id": "loop", "kind": "Send", "sendTarget": "recv", "sendLevel": 1.0 }])
        ))
        .is_err()
    );
    assert!(
        m.configure_group(group(
            1,
            0,
            serde_json::json!([{ "id": "back", "kind": "Duck Volume",
        "duck": { "threshold": -10.0, "ratio": 2.0, "attackTime": 0.1, "releaseTime": 0.3,
            "makeupGain": 0.0, "knee": 10.0, "sidechainMix": 1.0 } }])
        ))
        .is_ok()
    );
    assert!(
        m.configure_group(group(
            5,
            1,
            serde_json::json!([
        { "id": "send", "kind": "Send", "sendTarget": "recv", "sendLevel": 0.5 }])
        ))
        .is_ok()
    );
    assert!(
        m.configure_group(group(
            3,
            1,
            serde_json::json!([{ "id": "recv", "kind": "Receive" },
        { "id": "up", "kind": "Send", "sendTarget": "back", "sendLevel": 1.0 }])
        ))
        .is_ok()
    );
    assert!(
        m.configure_group(group(
            1,
            0,
            serde_json::json!([{ "id": "back", "kind": "Duck Volume",
        "duck": { "threshold": -10.0, "ratio": 2.0, "attackTime": 0.1, "releaseTime": 0.3,
            "makeupGain": 0.0, "knee": 10.0, "sidechainMix": 1.0 } },
        { "id": "down", "kind": "Send", "sendTarget": "recv", "sendLevel": 1.0 }])
        ))
        .is_err()
    );
    assert_eq!(m.group_nodes[&1].spec.effects.len(), 1);
}
#[test]
fn mixer_group_cycles_and_unsupported_effects_fail_without_replacing_valid_state() {
    let mut m = Mixer::new(MixerConfig::default());
    m.configure_group(filter_group(3, 4, "Lowpass")).unwrap();
    assert!(m.configure_group(filter_group(4, 3, "Highpass")).is_err());
    assert!(m.configure_group(filter_group(3, 0, "Normalize")).is_err());
    assert_eq!(m.group_nodes[&3].spec.parent, 4);
    assert_eq!(m.group_nodes[&3].spec.effects[0].kind, "Lowpass");
}
#[test]
fn active_simple_filters_need_a_measured_cutoff_and_compressors_their_parameters() {
    let spec = |bypass: bool, group_bypass: bool, effect: serde_json::Value| -> GroupSpec {
        let mut effect = effect;
        effect["bypass"] = bypass.into();
        serde_json::from_value(serde_json::json!({ "handle": 1, "parent": 0, "mixer": 1,
            "muted": false, "bypass": group_bypass, "effects": [effect] }))
        .unwrap()
    };
    let high = serde_json::json!({ "id": "h", "kind": "Highpass Simple", "cutoff": 23000.0 });
    let mut m = Mixer::new(MixerConfig::default());
    assert!(m.configure_group(spec(false, false, high.clone())).is_err());
    m.configure_group(spec(true, false, high.clone())).unwrap();
    m.configure_group(spec(false, true, high)).unwrap();
    let compressor = serde_json::json!({ "id": "c", "kind": "Compressor" });
    let mut m = Mixer::new(MixerConfig::default());
    assert!(
        m.configure_group(spec(false, false, compressor.clone()))
            .is_err()
    );
    m.configure_group(spec(true, false, compressor)).unwrap();
}
#[test]
fn measured_effect_changes_keep_the_unit_and_still_reject_placement_or_bypass() {
    for (kind, a, b) in [
        (
            "Normalize",
            serde_json::json!({"normalize": {"fade": 5000.0, "lowest": 0.1, "maximum": 20.0}}),
            serde_json::json!({"normalize": {"fade": 100.0, "lowest": 0.6, "maximum": 0.5}}),
        ),
        (
            "Pitch Shifter",
            serde_json::json!({"pitchShifter": {"pitch": 0.75}}),
            serde_json::json!({"pitchShifter": {"pitch": 1.5}}),
        ),
    ] {
        let group = |mut parameters: serde_json::Value| {
            parameters["id"] = "live".into();
            parameters["kind"] = kind.into();
            parameters["mixLevel"] = 0.25.into();
            parameters["slotWetMeasured"] = true.into();
            parameters["effectTransitionsMeasured"] = true.into();
            parameters["slotWetTransitionsMeasured"] = true.into();
            serde_json::from_value::<GroupSpec>(serde_json::json!({
                "handle": 1, "parent": 0, "mixer": 1, "muted": false, "bypass": false, "effects": [parameters]
            }))
            .unwrap()
        };
        let mut mixer = Mixer::new(MixerConfig::default());
        mixer.configure_group(group(a)).unwrap();
        mixer.group_nodes.get_mut(&1).unwrap().rendered = 1024;
        let mut next = group(b);
        next.effects[0].mix_level = Some(0.5);
        mixer.configure_group(next.clone()).unwrap();
        for edit in 0..4 {
            let mut rejected = next.clone();
            match edit {
                0 => rejected.effects[0].id = "new identity".into(),
                1 => rejected.effects[0].bypass = true,
                2 => rejected.effects[0].mix_level = None,
                _ => rejected.effects.clear(),
            }
            assert!(mixer.configure_group(rejected).is_err());
            assert_eq!(mixer.group_nodes[&1].spec, next);
        }
    }
    // A group without these limited effects keeps its ordinary bypass support.
    let mut mixer = Mixer::new(MixerConfig::default());
    let mut group = filter_group(1, 0, "Echo");
    mixer.configure_group(group.clone()).unwrap();
    mixer.group_nodes.get_mut(&1).unwrap().rendered = 1024;
    group.bypass = true;
    mixer.configure_group(group).unwrap();
}

#[test]
fn static_wet_changes_are_accepted_before_rendering_and_rejected_atomically_after_it() {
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
        let mut effect = parameters;
        effect["id"] = "wet".into();
        effect["kind"] = kind.into();
        effect["mixLevel"] = 0.5.into();
        effect["slotWetMeasured"] = true.into();
        let original: GroupSpec = serde_json::from_value(serde_json::json!({
            "handle": 1, "parent": 0, "mixer": 1, "muted": false, "bypass": false, "effects": [effect]
        })).unwrap();
        let mut mixer = Mixer::new(MixerConfig::default());
        mixer.configure_group(original.clone()).unwrap();
        let mut changed = original.clone();
        changed.effects[0].mix_level = Some(0.25);
        mixer.configure_group(changed).unwrap();
        mixer.configure_group(original.clone()).unwrap();
        mixer.group_nodes.get_mut(&1).unwrap().rendered = 1;
        mixer.configure_group(original.clone()).unwrap();
        // These generic fields are unused by these kernels. Group attenuation may
        // update its gain while a slot's wet level and kernel settings remain static.
        let mut unrelated = original.clone();
        unrelated.effects[0].gain = 0.25;
        unrelated.effects[0].cutoff = 1234.0;
        mixer.configure_group(unrelated).unwrap();
        mixer.configure_group(original.clone()).unwrap();
        for edit in 0..4 {
            let mut changed = original.clone();
            match edit {
                0 => changed.effects[0].mix_level = Some(0.25),
                1 => changed.effects[0].mix_level = None,
                2 => changed.effects[0].bypass = true,
                _ => changed.bypass = true,
            }
            assert!(
                mixer
                    .configure_group(changed)
                    .unwrap_err()
                    .to_string()
                    .contains("live parameter")
            );
            assert_eq!(mixer.group_nodes[&1].spec, original);
        }
    }
}

#[test]
fn flange_needs_valid_parameters_and_rejects_unmeasured_slot_wet_mixing() {
    let mut mixer = Mixer::new(MixerConfig::default());
    let mut spec = filter_group(3, 0, "Flange");
    assert!(mixer.configure_group(spec.clone()).is_err());
    spec.effects[0].bypass = true;
    mixer.configure_group(spec.clone()).unwrap();
    spec.effects[0].bypass = false;
    spec.effects[0].flange = Some(super::super::flange::FlangeSpec {
        dry: 0.45,
        wet: 0.55,
        depth: 1.0,
        rate: 0.1,
    });
    mixer.configure_group(spec.clone()).unwrap();
    spec.effects[0].mix_level = Some(0.5);
    assert!(
        mixer
            .configure_group(spec.clone())
            .unwrap_err()
            .to_string()
            .contains("wet mixing")
    );
    spec.effects[0].mix_level = None;
    spec.effects[0].flange.as_mut().unwrap().rate = 40.0;
    assert!(mixer.configure_group(spec).is_err());
    let before = mixer.config;
    assert!(
        mixer
            .reconfigure(MixerConfig {
                sample_rate: u32::MAX,
                ..before
            })
            .is_err()
    );
    assert_eq!(mixer.config, before);
    assert_eq!(mixer.group_nodes[&3].effects.len(), 1);
}
/// An unmeasured layout for every layout-limited effect.
const PROLOGIC: i32 = speaker_mode::PROLOGIC;
#[test]
fn pitch_rejects_unmeasured_contexts_and_preserves_state_on_rejection() {
    let mut mixer = Mixer::new(MixerConfig::default());
    let mut spec = filter_group(3, 0, "Pitch Shifter");
    assert!(mixer.configure_group(spec.clone()).is_err());
    spec.effects[0].pitch_shifter = Some(super::super::pitch::PitchSpec {
        pitch: 0.75,
        fft_size: 1024,
        max_channels: 0,
    });
    mixer.configure_group(spec.clone()).unwrap();
    let before = mixer.config;
    for config in [
        MixerConfig {
            buffer_size: 4096,
            ..before
        },
        MixerConfig {
            sample_rate: 22050,
            ..before
        },
        MixerConfig {
            speaker_mode: PROLOGIC,
            ..before
        },
    ] {
        assert!(mixer.reconfigure(config).is_err());
        assert_eq!(mixer.config, before);
    }
    spec.effects[0].mix_level = Some(0.5);
    assert!(
        mixer
            .configure_group(spec.clone())
            .unwrap_err()
            .to_string()
            .contains("wet mixing")
    );
    spec.effects[0].mix_level = None;
    mixer.group_nodes.get_mut(&3).unwrap().rendered = 1024;
    mixer.configure_group(spec.clone()).unwrap();
    spec.effects[0].pitch_shifter.as_mut().unwrap().pitch = 1.5;
    assert!(
        mixer
            .configure_group(spec.clone())
            .unwrap_err()
            .to_string()
            .contains("live parameter")
    );
    spec.effects[0].pitch_shifter.as_mut().unwrap().pitch = 0.75;
    spec.bypass = true;
    assert!(mixer.configure_group(spec).is_err());
    assert!(!mixer.group_nodes[&3].spec.bypass);
    assert_eq!(
        mixer.group_nodes[&3].spec.effects[0]
            .pitch_shifter
            .as_ref()
            .unwrap()
            .pitch,
        0.75
    );
}
#[test]
fn layout_limited_effects_fail_on_mono_and_other_unmeasured_outputs() {
    let measured = MixerConfig::default();
    let unmeasured = [
        MixerConfig {
            speaker_mode: 1,
            ..measured
        },
        MixerConfig {
            speaker_mode: 3,
            ..measured
        },
        MixerConfig {
            speaker_mode: 4,
            ..measured
        },
        MixerConfig {
            speaker_mode: 5,
            ..measured
        },
        MixerConfig {
            speaker_mode: 6,
            ..measured
        },
        MixerConfig {
            sample_rate: 22050,
            ..measured
        },
        MixerConfig {
            buffer_size: 512,
            ..measured
        },
        MixerConfig {
            speaker_mode: PROLOGIC,
            ..measured
        },
        MixerConfig {
            buffer_size: 4096,
            ..measured
        },
    ];
    // The Pitch Shifter is also measured with these buffers and layouts.
    let pitch_measured =
        |c: &MixerConfig| c.buffer_size == 512 || (1..=6).contains(&c.speaker_mode);
    for kind in ["Normalize", "Pitch Shifter"] {
        let mut spec = filter_group(3, 0, kind);
        spec.effects[0].normalize = Some(super::super::normalize::NormalizeSpec {
            fade: 5000.0,
            lowest: 0.1,
            maximum: 20.0,
        });
        spec.effects[0].pitch_shifter = Some(super::super::pitch::PitchSpec {
            pitch: 0.75,
            fft_size: 1024,
            max_channels: 0,
        });
        for config in unmeasured
            .into_iter()
            .filter(|c| kind != "Pitch Shifter" || !pitch_measured(c))
        {
            let mut mixer = Mixer::new(config);
            let error = mixer.configure_group(spec.clone()).unwrap_err().to_string();
            assert!(
                error.contains(&format!("{kind} is measured only at")),
                "{error}"
            );
            assert!(mixer.group_nodes.is_empty());
            let mut bypassed = spec.clone();
            bypassed.effects[0].bypass = true;
            mixer.configure_group(bypassed).unwrap();
        }
        let mut mixer = Mixer::new(measured);
        mixer.configure_group(spec.clone()).unwrap();
        mixer
            .reconfigure(MixerConfig {
                sample_rate: 44100,
                ..measured
            })
            .unwrap();
        let before = mixer.config;
        for config in unmeasured
            .into_iter()
            .filter(|c| kind != "Pitch Shifter" || !pitch_measured(c))
        {
            assert!(
                mixer
                    .reconfigure(config)
                    .unwrap_err()
                    .to_string()
                    .contains("measured only at")
            );
            assert_eq!(mixer.config, before);
        }
    }
    // A control outside these kinds: Flange keeps running on a mono output.
    let mut spec = filter_group(3, 0, "Flange");
    spec.effects[0].flange = Some(super::super::flange::FlangeSpec {
        dry: 0.45,
        wet: 0.55,
        depth: 1.0,
        rate: 0.1,
    });
    Mixer::new(unmeasured[0]).configure_group(spec).unwrap();
}
#[test]
fn normalize_rejects_unmeasured_configuration_and_live_changes_without_mutating_state() {
    let mut mixer = Mixer::new(MixerConfig::default());
    let mut spec = filter_group(3, 0, "Normalize");
    assert!(mixer.configure_group(spec.clone()).is_err());
    spec.effects[0].normalize = Some(super::super::normalize::NormalizeSpec {
        fade: 5000.0,
        lowest: 0.1,
        maximum: 20.0,
    });
    mixer.configure_group(spec.clone()).unwrap();
    let before = mixer.config;
    for config in [
        MixerConfig {
            buffer_size: 512,
            ..before
        },
        MixerConfig {
            sample_rate: 22050,
            ..before
        },
    ] {
        assert!(
            mixer
                .reconfigure(config)
                .unwrap_err()
                .to_string()
                .contains("measured only")
        );
        assert_eq!(mixer.config, before);
    }
    spec.effects[0].mix_level = Some(0.5);
    assert!(
        mixer
            .configure_group(spec.clone())
            .unwrap_err()
            .to_string()
            .contains("wet mixing")
    );
    spec.effects[0].mix_level = None;
    // A repeated managed submission retains the envelope; changing its settings must fail.
    mixer.group_nodes.get_mut(&3).unwrap().rendered = 1024;
    mixer.configure_group(spec.clone()).unwrap();
    spec.effects[0].normalize.as_mut().unwrap().fade = 100.0;
    assert!(
        mixer
            .configure_group(spec.clone())
            .unwrap_err()
            .to_string()
            .contains("live parameter")
    );
    spec.effects[0].normalize.as_mut().unwrap().fade = 5000.0;
    spec.bypass = true;
    assert!(mixer.configure_group(spec).is_err());
    assert!(!mixer.group_nodes[&3].spec.bypass);
    assert_eq!(
        mixer.group_nodes[&3].spec.effects[0]
            .normalize
            .as_ref()
            .unwrap()
            .fade,
        5000.0
    );
}
#[test]
fn malformed_echo_rates_fail_before_allocating_or_replacing_groups() {
    for delay in [500.0, 5000.0] {
        let mut mixer = Mixer::new(MixerConfig {
            sample_rate: i32::MAX as u32,
            ..Default::default()
        });
        let mut spec = filter_group(3, 0, "Echo");
        spec.effects[0].delay = delay;
        let error = mixer.configure_group(spec).unwrap_err();
        assert!(error.to_string().contains("8 MiB"));
        assert!(mixer.group_nodes.is_empty());

        let mut mixer = Mixer::new(MixerConfig::default());
        mixer.configure_group(filter_group(3, 0, "Echo")).unwrap();
        let before = mixer.config;
        let spec = mixer.group_nodes[&3].spec.clone();
        let error = mixer
            .reconfigure(MixerConfig {
                sample_rate: i32::MAX as u32,
                ..before
            })
            .unwrap_err();
        assert!(error.to_string().contains("8 MiB"));
        assert_eq!(mixer.config, before);
        assert_eq!(mixer.group_nodes[&3].spec, spec);
        assert_eq!(mixer.group_nodes[&3].effects.len(), 1);
    }
    // The resource limit still admits a five-second stereo delay at 384 kHz.
    let mut mixer = Mixer::new(MixerConfig {
        sample_rate: 384000,
        ..Default::default()
    });
    let mut spec = filter_group(3, 0, "Echo");
    spec.effects[0].delay = 5000.0;
    mixer.configure_group(spec).unwrap();
}

#[test]
fn echo_matches_complete_native_stereo_impulse_and_tone_tails() {
    for rate in [48000, 44100] {
        for (key, delay, decay, bypass) in [
            ("default_stereo", 500.0, 0.0, false),
            ("delay1_01", 1.01, 0.5, false),
            ("delay10_125", 10.125, 0.5, false),
            ("delay25_3", 25.3, 0.5, false),
            ("delay5000", 5000.0, 0.0, false),
            ("tone_stereo", 25.0, 0.5, false),
            ("effect_bypass", 25.0, 0.5, true),
        ] {
            let mut m = Mixer::new(MixerConfig {
                sample_rate: rate,
                ..Default::default()
            });
            let mut group = filter_group(3, 0, "Echo");
            group.effects[0].delay = delay;
            group.effects[0].decay = decay;
            group.effects[0].bypass = bypass;
            m.configure_group(group.clone()).unwrap();
            let mut input = vec![0.0; 8192 * 2];
            for frame in 0..8192 {
                for channel in 0..2 {
                    input[frame * 2 + channel] = if key == "tone_stereo" {
                        if frame < 4096 {
                            (0.125
                                * (2.0
                                    * std::f64::consts::PI
                                    * if channel == 0 { 400.0 } else { 1700.0 }
                                    * frame as f64
                                    / rate as f64)
                                    .sin()) as f32
                        } else {
                            0.0
                        }
                    } else if channel == 0 && (frame == 0 || frame == 2048) {
                        0.25
                    } else if channel == 1 && (frame == 31 || frame == 3072) {
                        -0.125
                    } else {
                        0.0
                    };
                }
            }
            m.add_clip(1, Clip::new(2, rate, input));
            source_with(&mut m, 7, 1, |p| p.group = 3);
            play(&mut m, 7, command::PLAY, 0.0);
            let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join(format!("../../tests/projects/mixerecho/Reference/unity-6000.0.71f1/rate-{rate}/{key}.master.f32"));
            let reference = std::fs::read(file).unwrap();
            let mut output = vec![0.0; reference.len() / 4];
            // Repeated graph submissions must preserve the delay after the source ends.
            for block in output.chunks_mut(2048) {
                m.configure_group(group.clone()).unwrap();
                m.render(block, 2);
            }
            for (i, (bytes, actual)) in reference.chunks_exact(4).zip(output).enumerate() {
                let native = f32::from_le_bytes(bytes.try_into().unwrap());
                assert!(
                    (native - actual).abs() <= 2e-5 + 2e-4 * native.abs(),
                    "{rate}/{key} sample {i}: native={native}, engine={actual}"
                );
            }
        }
    }
}

#[test]
fn dry_voice_matches_the_complete_native_step_capture() {
    let reference = include_bytes!(
        "../../../../tests/projects/mixerfilters/Reference/unity-6000.0.71f1/rate-48000/step_dry.master.f32"
    );
    for curve in [Vec::new(), vec![0.0; 65]] {
        let mut m = Mixer::new(MixerConfig::default());
        let input = (0..12288)
            .map(|i| if i < 2048 { 0.125 } else { 0.0 })
            .collect();
        m.add_clip(1, Clip::new(1, 48000, input));
        source_with(&mut m, 7, 1, |p| p.spatial_blend_curve = curve);
        play(&mut m, 7, command::PLAY, 0.0);
        let mut out = vec![0.0; reference.len() / 4];
        m.render(&mut out, 2);
        let failures: Vec<_> = reference
            .chunks_exact(4)
            .zip(&out)
            .enumerate()
            .filter_map(|(i, (bytes, actual))| {
                let expected = f32::from_le_bytes(bytes.try_into().unwrap());
                ((*actual - expected).abs() > 2e-5 + 2e-4 * expected.abs())
                    .then_some((i, expected, *actual))
            })
            .collect();
        assert!(
            failures.is_empty(),
            "every failing (sample, Native, engine): {failures:?}"
        );
    }
}
#[test]
fn lowpass_startup_matches_the_complete_native_step_at_both_rates() {
    let captures: [(u32, &[u8]); 2] = [
        (
            48000,
            include_bytes!(
                "../../../../tests/projects/mixerfilters/Reference/unity-6000.0.71f1/rate-48000/step_lp.master.f32"
            ),
        ),
        (
            44100,
            include_bytes!(
                "../../../../tests/projects/mixerfilters/Reference/unity-6000.0.71f1/rate-44100/step_lp.master.f32"
            ),
        ),
    ];
    for (rate, reference) in captures {
        let mut m = Mixer::new(MixerConfig {
            sample_rate: rate,
            ..Default::default()
        });
        m.configure_group(filter_group(3, 0, "Lowpass")).unwrap();
        m.add_clip(
            1,
            Clip::new(
                1,
                rate,
                (0..12288)
                    .map(|n| if n < 2048 { 0.125 } else { 0.0 })
                    .collect(),
            ),
        );
        source_with(&mut m, 7, 1, |p| p.group = 3);
        play(&mut m, 7, command::PLAY, 0.0);
        let mut out = vec![0.0; reference.len() / 4];
        m.render(&mut out, 2);
        let failures: Vec<_> = reference
            .chunks_exact(4)
            .zip(out)
            .enumerate()
            .filter_map(|(i, (bytes, value))| {
                let expected = f32::from_le_bytes(bytes.try_into().unwrap());
                ((value - expected).abs() > 2e-5 + 2e-4 * expected.abs())
                    .then_some((i, expected, value))
            })
            .collect();
        assert!(
            failures.is_empty(),
            "{rate}Hz every failing (sample, Native, engine): {failures:?}"
        );
    }
}

#[test]
fn highpass_startup_matches_the_complete_native_tone_capture() {
    let reference = include_bytes!(
        "../../../../tests/projects/mixerfilters/Reference/unity-6000.0.71f1/rate-48000/tone_hp.master.f32"
    );
    let mut m = Mixer::new(MixerConfig::default());
    m.configure_group(filter_group(3, 0, "Highpass")).unwrap();
    let input = (0..12288)
        .map(|i| {
            let t = i as f64 / 48000.0;
            (0.125 * (std::f64::consts::TAU * 400.0 * t).sin()
                + 0.0625 * (std::f64::consts::TAU * 6000.0 * t).sin()) as f32
        })
        .collect();
    m.add_clip(1, Clip::new(1, 48000, input));
    source_with(&mut m, 7, 1, |p| p.group = 3);
    play(&mut m, 7, command::PLAY, 0.0);
    let mut out = vec![0.0; reference.len() / 4];
    m.render(&mut out, 2);
    let failures: Vec<_> = reference
        .chunks_exact(4)
        .zip(&out)
        .enumerate()
        .filter_map(|(i, (bytes, actual))| {
            let expected = f32::from_le_bytes(bytes.try_into().unwrap());
            ((*actual - expected).abs() > 2e-5 + 2e-4 * expected.abs())
                .then_some((i, expected, *actual))
        })
        .collect();
    assert!(
        failures.is_empty(),
        "every failing (sample, Native, engine): {failures:?}"
    );
}

// ------------------------------------------------------------------ filter components
// Wiring controls only: the kernels are the AudioMixer ones measured in
// tests/projects/mixerfilters and tests/projects/mixerecho. No capture measures a filter
// component on an AudioSource, so these tests do not establish component parity.

fn component(id: u64, kind: i32, stage: i32) -> AudioFilterDescriptor {
    AudioFilterDescriptor {
        id,
        kind,
        stage,
        cutoff: 1000.0,
        resonance: 1.0,
        delay: 10.0,
        decay: 0.5,
        dry_mix: 1.0,
        wet_mix: 1.0,
        // The AudioReverbFilter defaults (6000.0.71f1, tests/projects/audioreverb).
        reverb: [
            0.0, 0.0, 0.0, 1.0, 0.5, -10000.0, 0.0, 0.0, 0.04, 100.0, 100.0, 5000.0, 0.0, 250.0,
        ],
    }
}

#[test]
fn listener_history_commands_reset_only_the_selected_owner_and_are_not_cached() {
    let mut mixer = Mixer::new(MixerConfig {
        sample_rate: 32000,
        buffer_size: 97,
        ..MixerConfig::default()
    });
    let original = [
        component(7, filter_kind::ECHO, 0),
        component(13, filter_kind::ECHO, filter_stage::AFTER_SCRIPTS),
    ];
    mixer.update_listener_filters(Ok(original.to_vec()), true, false);
    for filter in &mut mixer.listener_chain.filters {
        let mut input = vec![0.25; 2048];
        for block in input.chunks_mut(97 * 2) {
            filter.effect.process(block, false);
        }
    }
    let mut reconnect = original;
    reconnect[0].stage |= filter_stage::RECONNECTED;
    let packet = AudioFramePacket {
        filters: reconnect.as_ptr(),
        filter_count: reconnect.len() as i32,
        ..Default::default()
    };
    // Command bits do not participate in the Inspector-position ordering check.
    let decoded = unsafe { decode_listener_filters(&packet) }.unwrap();
    mixer.update_listener_filters(Ok(decoded), true, false);
    let mut changed = [0.0; 194];
    let mut retained = [0.0; 194];
    mixer.listener_chain.filters[0]
        .effect
        .process(&mut changed, false);
    mixer.listener_chain.filters[1]
        .effect
        .process(&mut retained, false);
    assert!(changed.iter().all(|sample| *sample == 0.0));
    assert!(retained.iter().any(|sample| sample.abs() > 0.1));
    assert_eq!(mixer.listener_filters, original);

    let mut input = vec![0.25; 2048];
    mixer.listener_chain.filters[0]
        .effect
        .process(&mut input, false);
    mixer.update_listener_filters(Ok(original.to_vec()), true, false);
    mixer.listener_chain.filters[0]
        .effect
        .process(&mut changed, false);
    assert!(changed.iter().any(|sample| sample.abs() > 0.1));
}

#[test]
fn listener_reconnection_preserves_lowpass_state_but_owner_recreation_clears_it() {
    let descriptor = component(7, filter_kind::LOWPASS, 0);
    let mut mixer = Mixer::new(MixerConfig {
        sample_rate: 32000,
        buffer_size: 97,
        ..MixerConfig::default()
    });
    mixer.update_listener_filters(Ok(vec![descriptor]), true, false);
    let mut input = vec![0.25; 2048];
    mixer.listener_chain.filters[0]
        .effect
        .process(&mut input, false);
    let command = |stage| AudioFilterDescriptor {
        stage,
        ..descriptor
    };
    mixer.update_listener_filters(Ok(vec![command(filter_stage::RECONNECTED)]), true, false);
    let mut tail = [0.0; 194];
    mixer.listener_chain.filters[0]
        .effect
        .process(&mut tail, false);
    assert!(tail.iter().any(|sample| sample.abs() > 0.1));

    mixer.update_listener_filters(Ok(vec![command(filter_stage::RECREATED)]), true, false);
    tail.fill(0.0);
    mixer.listener_chain.filters[0]
        .effect
        .process(&mut tail, false);
    assert!(tail.iter().all(|sample| *sample == 0.0));
}

#[test]
fn retained_listener_reverb_uses_the_new_layout_after_reconfiguration() {
    let mut mixer = Mixer::new(MixerConfig {
        speaker_mode: speaker_mode::QUAD,
        ..MixerConfig::default()
    });
    mixer.surround_effects = true;
    let descriptor = component(1, filter_kind::REVERB, 0);
    mixer.update_listener_filters(Ok(vec![descriptor]), false, true);
    mixer
        .reconfigure(MixerConfig {
            speaker_mode: speaker_mode::MODE_7POINT1,
            ..MixerConfig::default()
        })
        .unwrap();
    // An identical next frame leaves the existing listener chain in place.
    mixer.update_listener_filters(Ok(vec![descriptor]), false, true);
    let frames = 16384;
    let mut front = vec![0.0; frames * 2];
    let mut extra = vec![0.0; frames * 2 * 3];
    extra[frames * 2 * 2 + 123 * 2 + 1] = 0.25;
    let mut lanes = Lanes {
        samples: &mut extra,
        stride: frames * 2,
        offset: 0,
        channels: 6,
    };
    mixer.listener_chain.process_layout(
        &mut mixer.listener_lanes,
        &mut front,
        Some(&mut lanes),
        None,
        false,
        false,
    );
    assert!(
        front.iter().any(|v| v.abs() > 1e-6),
        "the new side speaker must feed the shared network"
    );
}

fn components() -> Vec<AudioFilterDescriptor> {
    vec![
        component(11, filter_kind::LOWPASS, filter_stage::BEFORE_SCRIPTS),
        AudioFilterDescriptor {
            cutoff: 300.0,
            resonance: 3.0,
            ..component(12, filter_kind::HIGHPASS, filter_stage::BEFORE_SCRIPTS)
        },
        component(13, filter_kind::ECHO, filter_stage::BEFORE_SCRIPTS),
    ]
}

/// The components run over `input` by the mixer kernels directly, each from a fresh state.
fn through(input: &[f32], filters: &[AudioFilterDescriptor], rate: u32) -> Vec<f32> {
    let mut out = input.to_vec();
    for d in filters {
        Effect::new(effect_spec(d), rate, 1024)
            .unwrap()
            .process(&mut out, false);
    }
    out
}

fn stereo_tone(frames: usize) -> Clip {
    let samples = (0..frames)
        .flat_map(|i| [0.5 * (i as f32 * 0.05).sin(), (i % 7) as f32 / 14.0 - 0.25])
        .collect();
    Clip::new(2, 48000, samples)
}

fn render_source(
    filters: &[AudioFilterDescriptor],
    flags: u32,
    clip: Clip,
    frames: usize,
) -> Vec<f32> {
    let mut m = Mixer::new(MixerConfig::default());
    m.add_clip(1, clip);
    source_with(&mut m, 7, 1, |p| {
        p.flags = flags;
        p.filters = filters.to_vec();
    });
    play(&mut m, 7, command::PLAY, 0.0);
    let mut out = vec![0.0; frames * 2];
    m.render(&mut out, 2);
    out
}

fn packet(clip: u64, flags: u32, filters: &[AudioFilterDescriptor]) -> AudioSourcePacket {
    AudioSourcePacket {
        clip,
        group: 0,
        position: Vector3::default(),
        velocity: Vector3::default(),
        volume: 1.0,
        pitch: 1.0,
        pan_stereo: 0.0,
        spatial_blend: 0.0,
        spread: 0.0,
        doppler_level: 1.0,
        min_distance: 1.0,
        max_distance: 500.0,
        reverb_zone_mix: 1.0,
        rolloff_mode: 0,
        priority: 128,
        flags,
        curve_length: 0,
        _pad: 0,
        rolloff_curve: std::ptr::null(),
        spatial_blend_curve: std::ptr::null(),
        spread_curve: std::ptr::null(),
        filter_count: filters.len() as i32,
        _pad2: 0,
        filters: if filters.is_empty() {
            std::ptr::null()
        } else {
            filters.as_ptr()
        },
        listener_position: Vector3::default(),
        listener_forward: Listener::default().forward,
        listener_up: Listener::default().up,
        doppler_listener_position: Vector3::default(),
        source_matrix: plugin::IDENTITY_MATRIX,
    }
}

#[test]
fn source_components_run_the_mixer_kernels_in_component_order() {
    let dry = render_source(&[], 0, stereo_tone(8192), 4096);
    assert!(dry.iter().any(|x| x.abs() > 0.1));
    let wet = render_source(&components(), 0, stereo_tone(8192), 4096);
    assert_eq!(wet, through(&dry, &components(), 48000));
    // Another order is another chain.
    let mut reversed = components();
    reversed.reverse();
    let other = render_source(&reversed, 0, stereo_tone(8192), 4096);
    assert_eq!(other, through(&dry, &reversed, 48000));
    assert_ne!(other, wet);
}

#[test]
fn a_source_without_components_or_with_bypassed_effects_is_unchanged() {
    let dry = render_source(&[], 0, stereo_tone(8192), 4096);
    // bypassEffects skips the components; the samples are the dry voice's.
    let bypassed = render_source(
        &components(),
        source_flags::BYPASS_EFFECTS,
        stereo_tone(8192),
        4096,
    );
    assert_eq!(bypassed, dry);
    // A NativeApi 15 style packet (no descriptors) decodes to no components.
    let params = unsafe { SourceParams::from_packet(&packet(1, 0, &[])) };
    assert!(params.filters.is_empty());
    assert_eq!(params.filters_rejected, None);
    // Count 0 never reads the pointer.
    let mut dangling = packet(1, 0, &[]);
    dangling.filters = std::ptr::NonNull::<AudioFilterDescriptor>::dangling().as_ptr();
    let params = unsafe { SourceParams::from_packet(&dangling) };
    assert!(params.filters.is_empty() && params.filters_rejected.is_none());
    // A source with components leaves another source's samples alone.
    let mut m = Mixer::new(MixerConfig::default());
    m.add_clip(1, stereo_tone(8192));
    source_with(&mut m, 7, 1, |p| p.flags = source_flags::KEEP_OUTPUT);
    source_with(&mut m, 8, 1, |p| p.filters = components());
    play(&mut m, 7, command::PLAY, 0.0);
    play(&mut m, 8, command::PLAY, 0.0);
    let mut out = vec![0.0; 4096 * 2];
    m.render(&mut out, 2);
    let mut left = vec![0.0; 4096];
    assert!(m.output_data(7, 0, &mut left, -1));
    let alone: Vec<f32> = dry.chunks_exact(2).map(|f| f[0]).collect();
    assert_eq!(left, alone);
}

#[test]
fn component_state_belongs_to_one_source_and_one_channel() {
    // A left-only impulse: the right channel stays silent through every component.
    let mut impulse = vec![0.0; 4096 * 2];
    impulse[100 * 2] = 0.5;
    let filters = components();
    let alone = render_source(&filters, 0, Clip::new(2, 48000, impulse.clone()), 2048);
    assert!(alone.chunks_exact(2).all(|f| f[1] == 0.0));
    assert!(alone[600 * 2..].chunks_exact(2).any(|f| f[0].abs() > 1e-6));
    // The same component identities on a second, silent source share nothing.
    let mut m = Mixer::new(MixerConfig::default());
    m.add_clip(1, Clip::new(2, 48000, impulse));
    m.add_clip(2, Clip::new(2, 48000, vec![0.0; 4096 * 2]));
    source_with(&mut m, 7, 1, |p| {
        p.flags = source_flags::KEEP_OUTPUT;
        p.filters = filters.clone();
    });
    source_with(&mut m, 8, 2, |p| {
        p.flags = source_flags::KEEP_OUTPUT;
        p.filters = filters.clone();
    });
    play(&mut m, 7, command::PLAY, 0.0);
    play(&mut m, 8, command::PLAY, 0.0);
    let mut out = vec![0.0; 2048 * 2];
    m.render(&mut out, 2);
    let mut silent = vec![1.0; 2048];
    assert!(m.output_data(8, 0, &mut silent, -1));
    assert!(silent.iter().all(|x| *x == 0.0));
    let mut heard = vec![0.0; 2048];
    assert!(m.output_data(7, 0, &mut heard, -1));
    let expected: Vec<f32> = alone.chunks_exact(2).map(|f| f[0]).collect();
    assert_eq!(heard, expected);
}

#[test]
fn unchanged_components_keep_their_state_and_a_new_identity_starts_empty() {
    fn run(update: impl Fn(&mut Mixer, usize)) -> Vec<f32> {
        let mut m = Mixer::new(MixerConfig::default());
        m.add_clip(1, stereo_tone(8192));
        source_with(&mut m, 7, 1, |p| p.filters = components());
        play(&mut m, 7, command::PLAY, 0.0);
        let mut out = vec![0.0; 4096 * 2];
        for (block, chunk) in out.chunks_mut(512 * 2).enumerate() {
            update(&mut m, block);
            m.render(chunk, 2);
        }
        out
    }
    let steady = run(|_, _| {});
    // The engine sends the packet every frame: equal descriptors change nothing.
    assert_eq!(
        run(|m, _| source_with(m, 7, 1, |p| p.filters = components())),
        steady
    );
    // A replaced component (new instance ID) restarts its history.
    let replaced = run(|m, block| {
        let mut filters = components();
        if block >= 4 {
            filters[2].id = 99;
        }
        source_with(m, 7, 1, |p| p.filters = filters);
    });
    assert_eq!(replaced[..2048 * 2], steady[..2048 * 2]);
    assert_ne!(replaced[2048 * 2..], steady[2048 * 2..]);
}

#[test]
fn stop_and_the_end_of_playback_restart_the_components_empty() {
    let first = render_source(&components(), 0, stereo_tone(1024), 2048);
    let mut m = Mixer::new(MixerConfig::default());
    m.add_clip(1, stereo_tone(1024));
    source_with(&mut m, 7, 1, |p| p.filters = components());
    // Natural end: the voice finishes inside the first 2048 frames.
    play(&mut m, 7, command::PLAY, 0.0);
    let mut out = vec![0.0; 2048 * 2];
    m.render(&mut out, 2);
    assert_eq!(out, first);
    assert_eq!(m.source_state(7).main, voice_state::NONE);
    m.render(&mut out, 2);
    play(&mut m, 7, command::PLAY, 0.0);
    m.render(&mut out, 2);
    assert_eq!(out, first);
    // Stop inside the clip; the idle source restarts its components before it plays again.
    // (Stop and Play in one update keep them: stop_and_play_in_one_update_keep_...)
    play(&mut m, 7, command::PLAY, 0.0);
    m.render(&mut out[..512 * 2], 2);
    play(&mut m, 7, command::STOP, 0.0);
    m.render(&mut out[..64 * 2], 2);
    play(&mut m, 7, command::PLAY, 0.0);
    m.render(&mut out, 2);
    assert_eq!(out, first);
}

#[test]
fn explicit_stop_freezes_component_histories_across_idle_device_periods() {
    for rate in [44100, 48000] {
        for shot in [false, true] {
            let run = |idle_period: usize| {
                let mut m = Mixer::new(MixerConfig {
                    sample_rate: rate,
                    ..Default::default()
                });
                let mut clip = stereo_tone(16384);
                clip.rate = rate;
                m.add_clip(1, clip);
                source_with(&mut m, 7, 1, |p| {
                    p.flags = source_flags::COMPONENT_HISTORY;
                    p.filters = components();
                });
                let start = |m: &mut Mixer| {
                    if shot {
                        m.command(
                            7,
                            &AudioSourceCommand {
                                kind: command::PLAY_ONE_SHOT,
                                clip: 1,
                                volume_scale: 1.0,
                                ..Default::default()
                            },
                        );
                    } else {
                        play(m, 7, command::PLAY, 0.0);
                    }
                };
                start(&mut m);
                m.render(&mut vec![0.0; 4096 * 2], 2);
                play(&mut m, 7, command::STOP, 0.0);
                if idle_period > 0 {
                    let mut idle = vec![1.0; idle_period * 2];
                    for _ in 0..7 {
                        m.render(&mut idle, 2);
                        assert!(idle.iter().all(|v| *v == 0.0));
                    }
                }
                start(&mut m);
                let mut replay = vec![0.0; 2048 * 2];
                m.render(&mut replay, 2);
                replay
            };
            let immediate = run(0);
            for period in [100, 257, 1024, 1300] {
                assert_eq!(
                    run(period),
                    immediate,
                    "rate={rate} shot={shot} period={period}"
                );
            }
            let mut fresh_clip = stereo_tone(16384);
            fresh_clip.rate = rate;
            let fresh = render_source(&components(), 0, fresh_clip, 2048);
            assert_ne!(immediate, fresh);
        }
    }
}

#[test]
fn disabled_component_freezes_history_while_other_units_continue() {
    let mut descriptors = components();
    let mut paused = FilterChain::default();
    let mut expected = FilterChain::default();
    for chain in [&mut paused, &mut expected] {
        chain.apply(&descriptors, 48000, 1024, true).unwrap();
    }
    let mut a = stereo_tone(4096).samples;
    let mut b = a.clone();
    paused.process(&mut a[..2048], None, false);
    expected.process(&mut b[..2048], None, false);
    descriptors[2].stage |= filter_stage::BYPASSED;
    paused.apply(&descriptors, 48000, 1024, true).unwrap();
    paused.process(&mut a[2048..4096], None, false);
    // Only the Echo is bypassed. The two preceding filters keep processing.
    for filter in &mut expected.filters[..2] {
        filter.effect.process(&mut b[2048..4096], false);
    }
    assert_eq!(a[..4096], b[..4096]);
    descriptors[2].stage &= !filter_stage::BYPASSED;
    paused.apply(&descriptors, 48000, 1024, true).unwrap();
    paused.process(&mut a[4096..], None, false);
    expected.process(&mut b[4096..], None, false);
    assert_eq!(a, b);
}

fn impulse_clip(frames: usize) -> Clip {
    // After the voice's start ramp.
    let mut samples = vec![0.0; frames * 2];
    samples[2 * 200] = 0.5;
    Clip::new(2, 48000, samples)
}

/// Native (tests/projects/audioreverb): after the last voice ends the chain runs to the end
/// of the next DSP buffer, then its tail is cut.
#[test]
fn components_run_one_dsp_buffer_past_the_last_voice() {
    // Reverb Delay 0: the late reverb rings through the whole next buffer.
    let mut reverb = component(1, filter_kind::REVERB, filter_stage::BEFORE_SCRIPTS);
    reverb.reverb[8] = 0.0;
    // The 300-frame clip ends in the first 1024-frame buffer: the tail stops at 2048.
    let mut m = Mixer::new(MixerConfig::default());
    m.add_clip(1, impulse_clip(300));
    source_with(&mut m, 7, 1, |p| p.filters = vec![reverb]);
    play(&mut m, 7, command::PLAY, 0.0);
    m.update_suspension();
    let mut out = vec![0.0; 2 * 4096];
    m.render(&mut out, 2);
    assert!(out[2 * 200] != 0.0);
    assert!(out[2 * 2040..2 * 2048].iter().any(|v| v.abs() > 1e-6));
    assert!(out[2 * 2048..].iter().all(|v| *v == 0.0));
}

/// Placement is measured independently of the common source path: feed
/// the captured dry spatial PCM into the shared cores and compare every output sample.
#[test]
fn source_filter_cores_follow_captured_spatialization_at_both_rates() {
    use std::io::Read;
    for rate in [48000, 44100] {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/projects/audiodistortion/Reference/unity-6000.0.71f1")
            .join(format!("spatial-rate-{rate}"));
        let read = |case: &str| {
            let file = std::fs::File::open(root.join(format!("{case}.master.f32.gz"))).unwrap();
            let mut bytes = Vec::new();
            flate2::read::GzDecoder::new(file)
                .read_to_end(&mut bytes)
                .unwrap();
            bytes
                .chunks_exact(4)
                .map(|b| f32::from_le_bytes(b.try_into().unwrap()))
                .collect::<Vec<_>>()
        };
        for mono in [0, 1] {
            for context in [
                "front", "side", "spread", "blend", "pitch", "doppler", "zone",
            ] {
                let dry = read(&format!("spatial_dry_{context}_mono{mono}"));
                for (kind, name) in [
                    (filter_kind::DISTORTION, "dist"),
                    (filter_kind::CHORUS, "chorus"),
                ] {
                    let case = format!("spatial_{name}_{context}_mono{mono}");
                    let expected = read(&case);
                    let descriptor = AudioFilterDescriptor {
                        cutoff: 0.5,
                        reverb: [
                            0.25, 0.75, 0.375, 0.125, 17.5, 5.0, 0.5, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0,
                            0.0,
                        ],
                        ..component(1, kind, 0)
                    };
                    let mut effect = Effect::new(effect_spec(&descriptor), rate, 1024).unwrap();
                    let mut actual = dry.clone();
                    for chunk in actual.chunks_mut(BLOCK * 2) {
                        effect.process(chunk, false);
                    }
                    let failures: Vec<_> = actual
                        .iter()
                        .zip(&expected)
                        .enumerate()
                        .filter_map(|(i, (a, e))| {
                            ((a - e).abs() > 2e-5 + 2e-4 * e.abs()).then_some((i, *e, *a))
                        })
                        .collect();
                    assert!(failures.is_empty(), "{rate} {case}: {failures:?}");
                }
            }
        }
    }
}

// The exact cutoff frames are captured by tests/projects/audioreverb at both rates.
// Device callback sizes must not change those frames or the preceding waveform.
#[test]
fn component_tail_cutoff_is_independent_of_device_period_and_last_voice_kind() {
    for rate in [48000, 44100] {
        for frames in [11264_usize, 11265, 11519, 11521, 12287, 12289, 12500, 12801] {
            for shot in [false, true] {
                let render = |period: usize| {
                    let mut m = Mixer::new(MixerConfig {
                        sample_rate: rate,
                        ..Default::default()
                    });
                    let mut clip = impulse_clip(frames);
                    clip.rate = rate;
                    m.add_clip(1, clip);
                    let mut reverb = component(1, filter_kind::REVERB, 0);
                    reverb.reverb[8] = 0.0;
                    source_with(&mut m, 7, 1, |p| {
                        p.flags = source_flags::COMPONENT_FILTER_TAIL;
                        p.filters = vec![reverb];
                    });
                    play(&mut m, 7, command::PLAY, 0.0);
                    if shot {
                        // A main voice ends earlier than the last one-shot.
                        m.command(
                            7,
                            &AudioSourceCommand {
                                kind: command::SET_SCHEDULED_END,
                                time: (frames - 100) as f64 / rate as f64,
                                ..Default::default()
                            },
                        );
                        m.command(
                            7,
                            &AudioSourceCommand {
                                kind: command::PLAY_ONE_SHOT,
                                clip: 1,
                                volume_scale: 0.5,
                                ..Default::default()
                            },
                        );
                    }
                    let mut out = vec![0.0; 16384 * 2];
                    for chunk in out.chunks_mut(period * 2) {
                        m.render(chunk, 2);
                    }
                    out
                };
                let reference = render(1024);
                let cutoff = frames.div_ceil(1024) * 1024 + 1024;
                assert!(
                    reference[(cutoff - 16) * 2..cutoff * 2]
                        .iter()
                        .any(|v| v.abs() > 1e-8)
                );
                assert!(reference[cutoff * 2..].iter().all(|v| *v == 0.0));
                for period in [100, 255, 257, 441, 1000, 1300] {
                    assert_eq!(
                        render(period),
                        reference,
                        "rate={rate}, frames={frames}, shot={shot}, period={period}"
                    );
                }
            }
        }
    }
}

#[test]
fn listener_snapshot_retains_its_sample_when_the_global_listener_changes() {
    for rate in [48000, 44100] {
        let setup = |relative: bool| {
            let mut m = Mixer::new(MixerConfig {
                sample_rate: rate,
                ..Default::default()
            });
            m.listener.velocity.z = 20.0;
            m.add_clip(1, ramp_clip(8192, rate));
            source_with(&mut m, 7, 1, |p| {
                p.flags = source_flags::SPATIAL_STEREO;
                p.spatial_blend = 1.0;
                p.position.z = 10.0;
                if relative {
                    p.listener_snapshot = Some((Listener::default(), Vector3::default()));
                    p.velocity.z = -20.0;
                }
            });
            play(&mut m, 7, command::PLAY, 0.0);
            m
        };
        let mut absolute = setup(false);
        let mut relative = setup(true);
        let mut expected = vec![0.0; 2048];
        let mut actual = vec![0.0; 2048];
        absolute.render(&mut expected, 2);
        relative.render(&mut actual, 2);
        assert_eq!(actual, expected);
        relative.listener.velocity.z = 40.0;
        relative.listener.position.x = 3.0;
        relative.listener.forward = Vector3 {
            x: 1.0,
            y: 0.0,
            z: 0.0,
        };
        absolute.render(&mut expected, 2);
        relative.render(&mut actual, 2);
        assert_eq!(actual, expected);
        assert_eq!(
            relative.source_state(7).position,
            absolute.source_state(7).position
        );
        absolute.listener.velocity.z = 40.0;
        absolute.render(&mut expected, 2);
        relative.render(&mut actual, 2);
        assert_ne!(actual, expected);
    }
}

#[test]
fn voice_zone_send_omits_completion_buffer_before_components_across_device_periods() {
    for rate in [48000, 44100] {
        for frames in [1024_usize, 1025, 11265, 12288] {
            for shot in [false, true] {
                let render = |period: usize, filtered: bool, last_sample: f32| {
                    let mut m = Mixer::new(MixerConfig {
                        sample_rate: rate,
                        ..Default::default()
                    });
                    let mut clip = impulse_clip(frames);
                    clip.rate = rate;
                    // The final buffer has a nonzero sample, distinct from an earlier impulse.
                    clip.samples[2 * (frames - 1)] = last_sample;
                    m.add_clip(1, clip);
                    let mut short = impulse_clip(frames / 2);
                    short.rate = rate;
                    m.add_clip(2, short);
                    let mut zone = component(100, filter_kind::REVERB, 0);
                    zone.reverb[0] = -10000.0;
                    zone.reverb[8] = 0.0;
                    m.update_zone(&zone, true);
                    source_with(&mut m, 7, 1, |p| {
                        p.flags = source_flags::ZONE_VOICE_SEND | source_flags::SPATIAL_STEREO;
                        if filtered {
                            p.filters = vec![component(7, filter_kind::DISTORTION, 0)];
                        }
                    });
                    play(&mut m, 7, command::PLAY, 0.0);
                    if shot {
                        m.command(
                            7,
                            &AudioSourceCommand {
                                kind: command::PLAY_ONE_SHOT,
                                clip: 2,
                                volume_scale: 0.5,
                                ..Default::default()
                            },
                        );
                    }
                    let mut out = vec![0.0; 16384 * 2];
                    for chunk in out.chunks_mut(period * 2) {
                        m.render(chunk, 2);
                    }
                    // Inspect the zone's histories directly: component output cannot affect them.
                    let zone = m.zone.as_mut().unwrap();
                    let mut tail = vec![0.0; 16384 * 2];
                    zone.reverb.process(&mut tail);
                    (out, tail)
                };
                let reference = render(1024, false, 0.6);
                let no_last_sample = render(1024, false, 0.0);
                assert_eq!(
                    reference.1, no_last_sample.1,
                    "completion sample reached the zone"
                );
                assert_ne!(
                    reference.0, no_last_sample.0,
                    "completion sample disappeared from dry output"
                );
                if frames > 1024 {
                    assert!(
                        reference.1.iter().any(|v| v.abs() > 1e-8),
                        "earlier voice samples did not reach the zone"
                    );
                }
                assert_eq!(
                    reference.1,
                    render(1024, true, 0.6).1,
                    "source components changed the send"
                );
                for period in [100, 255, 257, 441, 1000, 1300] {
                    assert_eq!(
                        render(period, false, 0.6),
                        reference,
                        "{rate} {frames} {shot} {period}"
                    );
                }
            }
        }
    }
}

#[test]
fn listener_reverb_runs_on_the_mix_except_bypassing_unrouted_sources() {
    let listen = |bypass: u32| {
        let mut m = Mixer::new(MixerConfig::default());
        m.add_clip(1, impulse_clip(300));
        m.update_listener_filters(Ok(vec![component(5, filter_kind::REVERB, 0)]), false, false);
        source_with(&mut m, 7, 1, |p| {
            p.flags = bypass;
        });
        play(&mut m, 7, command::PLAY, 0.0);
        m.update_suspension();
        let mut out = vec![0.0; 2 * 4096];
        m.render(&mut out, 2);
        assert!(out[2 * 200] != 0.0);
        out
    };
    // The listener's tail outlives the source.
    assert!(listen(0)[2 * 2048..].iter().any(|v| v.abs() > 1e-6));
    assert!(
        listen(source_flags::BYPASS_LISTENER_EFFECTS)[2 * 201..]
            .iter()
            .all(|v| *v == 0.0)
    );
    assert_eq!(listen(source_flags::BYPASS_EFFECTS), listen(0));
    let mut m = Mixer::new(MixerConfig::default());
    m.update_listener_filters(Err(anyhow::anyhow!("refused")), false, false);
    assert!(m.listener_chain.filters.is_empty());
}

#[test]
fn measured_zone_return_bypasses_listener_components_at_partial_periods() {
    let render = |zone: bool, listener: bool, measured: bool| {
        let mut mixer = Mixer::new(MixerConfig {
            sample_rate: 32000,
            buffer_size: 97,
            ..MixerConfig::default()
        });
        let clip = Clip::new(1, 32000, vec![0.0625; 12000]);
        mixer.add_clip(1, clip);
        if zone {
            let mut descriptor = component(1, filter_kind::REVERB, 0);
            descriptor.reverb = [
                -10000.0, -500.0, -300.0, 0.3, 0.7, -500.0, 0.007, -500.0, 0.011, 100.0, 100.0,
                5000.0, 0.0, 250.0,
            ];
            mixer.update_zone(&descriptor, measured);
        }
        if listener {
            let mut descriptor = component(2, filter_kind::DISTORTION, 0);
            descriptor.cutoff = 0.75;
            mixer.update_listener_filters(Ok(vec![descriptor]), false, false);
        }
        source_with(&mut mixer, 7, 1, |_| {});
        play(&mut mixer, 7, command::PLAY, 0.0);
        mixer.update_suspension();
        let mut output = vec![0.0; 8192 * 2];
        mixer.render(&mut output, 2);
        output
    };
    let dry = render(false, false, true);
    let filtered = render(false, true, true);
    let zone = render(true, false, true);
    let combined = render(true, true, true);
    assert!(zone.iter().zip(&dry).any(|(a, b)| (a - b).abs() > 0.001));
    for i in 0..combined.len() {
        assert!((combined[i] - (filtered[i] + zone[i] - dry[i])).abs() < 2e-5);
    }
    let legacy_zone = render(true, false, false);
    let legacy_combined = render(true, true, false);
    assert!(
        legacy_combined
            .iter()
            .enumerate()
            .any(|(i, actual)| (actual - (filtered[i] + legacy_zone[i] - dry[i])).abs() > 0.001)
    );
}

#[test]
fn zone_startup_compatibility_changes_the_first_audible_reflection() {
    let mut descriptor = component(1, filter_kind::REVERB, 0);
    descriptor.reverb = [
        -10000.0, 0.0, 0.0, 1.0, 0.5, 0.0, 0.0, -10000.0, 0.0, 100.0, 100.0, 5000.0, 0.0, 250.0,
    ];
    let first = |measured| {
        let mut mixer = Mixer::new(MixerConfig::default());
        mixer.update_zone(&descriptor, measured);
        let mut input = [0.25, 0.25];
        mixer.zone.as_mut().unwrap().reverb.process(&mut input);
        input
    };
    let legacy = first(false);
    let measured = first(true);
    assert!(legacy[0] > measured[0] + 0.01);
    assert!(measured.iter().all(|value| value.abs() < 1e-5));
}

#[test]
fn uncapturable_periods_do_not_prepare_listener_return_storage() {
    for mode in [speaker_mode::MONO, speaker_mode::MODE_7POINT1] {
        let mut mixer = Mixer::new(MixerConfig {
            buffer_size: u32::MAX,
            speaker_mode: mode,
            ..Default::default()
        });
        assert_eq!(mixer.capture_listener_return.capacity(), 0);
        let output = mixer.capture(2048, Vec::new()).unwrap();
        assert!(output.samples.is_empty());
        assert_eq!(mixer.frames(), 0);
        mixer
            .reconfigure(MixerConfig {
                buffer_size: 97,
                speaker_mode: mode,
                ..Default::default()
            })
            .unwrap();
        let output = mixer
            .capture(97 * mixer.config.output_channels(), Vec::new())
            .unwrap();
        assert_eq!(output.samples.len(), 97 * mixer.config.output_channels());
        assert_eq!(mixer.frames(), 97);
    }
}

#[test]
fn listener_scripts_preserve_independent_zone_and_bypass_returns_in_both_render_paths() {
    use std::cell::Cell;
    thread_local! {
        static GAIN: Cell<f32> = const { Cell::new(1.0) };
        static CALLS: Cell<usize> = const { Cell::new(0) };
    }
    extern "C" fn script(kind: i32, _: u64, data: *mut f32, frames: i32, channels: i32, _: i64) {
        if kind == callback::LISTENER_FILTER {
            CALLS.with(|v| v.set(v.get() + 1));
            let gain = GAIN.with(Cell::get);
            for value in
                unsafe { std::slice::from_raw_parts_mut(data, (frames * channels) as usize) }
            {
                *value *= gain;
            }
        }
    }
    for period in [97_usize, 1024] {
        for mode in [
            speaker_mode::MONO,
            speaker_mode::STEREO,
            speaker_mode::SURROUND,
            speaker_mode::MODE_7POINT1,
        ] {
            for capture in [false, true] {
                let render = |gain, zone_on, bypass, routed, measured| {
                    GAIN.with(|v| v.set(gain));
                    CALLS.with(|v| v.set(0));
                    let config = MixerConfig {
                        buffer_size: period as u32,
                        speaker_mode: mode,
                        ..Default::default()
                    };
                    let channels = config.output_channels();
                    let frames = 8192_usize.div_ceil(period) * period;
                    let mut m = Mixer::new(config);
                    m.surround_effects = measured;
                    m.listener_filter = true;
                    m.set_callback(Some(script));
                    if zone_on {
                        let mut zone = component(1, filter_kind::REVERB, 0);
                        zone.reverb = [
                            -10000.0, -1000.0, -99.0, 1.49, 0.83, -2601.0, 0.007, 200.0, 0.011,
                            100.0, 100.0, 5000.0, 0.0, 250.0,
                        ];
                        m.update_zone(&zone, true);
                    }
                    if routed {
                        let mut group = filter_group(3, 0, "Attenuation");
                        group.mixer = 3;
                        group.effects[0].gain = 1.0;
                        m.configure_group(group).unwrap();
                    }
                    m.add_clip(1, Clip::new(1, 48000, vec![0.125; frames + period]));
                    source_with(&mut m, 7, 1, |p| {
                        if bypass {
                            p.flags |= source_flags::BYPASS_LISTENER_EFFECTS;
                        }
                        if routed {
                            p.group = 3;
                        }
                    });
                    play(&mut m, 7, command::PLAY, 0.0);
                    m.update_suspension();
                    let mut output = vec![0.0; frames * channels];
                    for (index, block) in output.chunks_mut(period * channels).enumerate() {
                        // First activation is warm before measuring the steady audio path.
                        if index > 0 {
                            crate::tests::allocations::start();
                        }
                        if capture {
                            m.render_capture_block(block);
                        } else {
                            m.render(block, channels);
                        }
                        if index > 0 {
                            let allocations = crate::tests::allocations::finish();
                            assert_eq!(allocations, 0, "post-listener render allocated");
                        }
                    }
                    let per_block = if capture { 1 } else { period.div_ceil(BLOCK) };
                    assert_eq!(CALLS.with(Cell::get), frames / period * per_block);
                    output
                };
                let zero = render(0.0, true, false, false, true);
                let one = render(1.0, true, false, false, true);
                let two = render(2.0, true, false, false, true);
                assert!(
                    zero.iter().any(|v| v.abs() > 1e-6),
                    "zone return was silenced by the script"
                );
                for ((zero, one), two) in zero.iter().zip(&one).zip(&two) {
                    assert!((zero + two - 2.0 * one).abs() < 1e-6);
                }
                assert!(
                    render(0.0, false, false, false, true)
                        .iter()
                        .all(|v| *v == 0.0)
                );
                assert!(
                    render(0.0, false, true, false, true)
                        .iter()
                        .any(|v| v.abs() > 0.01)
                );
                assert!(
                    render(0.0, false, true, true, true)
                        .iter()
                        .all(|v| *v == 0.0)
                );
                // Other compatibility contexts retain their previous component-only route.
                assert!(
                    render(0.0, false, true, false, false)
                        .iter()
                        .all(|v| *v == 0.0)
                );
            }
        }
    }
}

#[test]
fn reverb_zones_take_each_sources_send_and_restart_empty_with_a_new_id() {
    let zone = |id: u64| AudioFilterDescriptor {
        reverb: [
            -10000.0, -1000.0, -99.0, 1.49, 0.83, -2601.0, 0.007, 200.0, 0.011, 100.0, 100.0,
            5000.0, 0.0, 250.0,
        ],
        ..component(id, filter_kind::REVERB, 0)
    };
    let listen = |send: f32| {
        let mut m = Mixer::new(MixerConfig::default());
        m.add_clip(1, impulse_clip(300));
        m.update_zone(&zone(1), true);
        source_with(&mut m, 7, 1, |p| p.reverb_zone_mix = send);
        play(&mut m, 7, command::PLAY, 0.0);
        m.update_suspension();
        let mut out = vec![0.0; 2 * 4096];
        m.render(&mut out, 2);
        assert!(out[2 * 200] != 0.0);
        (m, out)
    };
    // The tail outlives the source; no send (bypassReverbZones) leaves the dry signal alone.
    let (mut m, out) = listen(1.0);
    assert!(out[2 * 2048..].iter().any(|v| v.abs() > 1e-6));
    assert!(listen(0.0).1[2 * 201..].iter().all(|v| *v == 0.0));
    // The same id keeps the tail, a new one starts empty, kind 0 removes the reverb.
    m.update_zone(&zone(1), true);
    let mut tail = vec![0.0; 2 * 1024];
    m.render(&mut tail, 2);
    assert!(tail.iter().any(|v| v.abs() > 1e-6));
    m.update_zone(&zone(2), true);
    m.render(&mut tail, 2);
    assert!(tail.iter().all(|v| *v == 0.0));
    m.update_zone(&AudioFilterDescriptor::default(), true);
    assert!(m.zone.is_none());
}

#[test]
fn components_sit_above_or_below_the_on_audio_filter_read_scripts() {
    use std::cell::RefCell;
    #[derive(Default)]
    struct Trace {
        input: Vec<f32>,
        emitted: Vec<f32>,
    }
    thread_local! { static TRACE: RefCell<Trace> = RefCell::new(Trace::default()); }
    extern "C" fn script(kind: i32, _: u64, data: *mut f32, frames: i32, channels: i32, _: i64) {
        if kind != callback::SOURCE_FILTER {
            return;
        }
        let values = unsafe { std::slice::from_raw_parts_mut(data, (frames * channels) as usize) };
        TRACE.with(|trace| {
            let mut trace = trace.borrow_mut();
            trace.input.extend_from_slice(values);
            for value in values.iter_mut() {
                *value *= 0.5;
            }
            trace.emitted.extend_from_slice(values);
        });
    }
    let run = |stage: Option<i32>| -> (Vec<f32>, Trace) {
        TRACE.with(|trace| *trace.borrow_mut() = Trace::default());
        let mut m = Mixer::new(MixerConfig::default());
        m.set_callback(Some(script));
        m.add_clip(1, stereo_tone(8192));
        let filters: Vec<_> = stage.map_or(Vec::new(), |stage| {
            vec![AudioFilterDescriptor {
                cutoff: 300.0,
                ..component(12, filter_kind::HIGHPASS, stage)
            }]
        });
        source_with(&mut m, 7, 1, |p| {
            p.flags = source_flags::FILTER;
            p.filters = filters;
        });
        play(&mut m, 7, command::PLAY, 0.0);
        let mut out = vec![0.0; 2048 * 2];
        m.render(&mut out, 2);
        (
            out,
            TRACE.with(|trace| std::mem::take(&mut *trace.borrow_mut())),
        )
    };
    let highpass = [AudioFilterDescriptor {
        cutoff: 300.0,
        ..component(12, filter_kind::HIGHPASS, filter_stage::BEFORE_SCRIPTS)
    }];
    let (dry, plain) = run(None);
    assert_eq!(dry, plain.emitted[..dry.len()]);
    // Above the scripts: they receive the filtered voice.
    let (out, above) = run(Some(filter_stage::BEFORE_SCRIPTS));
    assert_eq!(above.input, through(&plain.input, &highpass, 48000));
    assert_eq!(out, above.emitted[..out.len()]);
    // Below them: they receive the voice, the component filters what they emit.
    let (out, below) = run(Some(filter_stage::AFTER_SCRIPTS));
    assert_eq!(below.input, plain.input);
    assert_eq!(out, through(&below.emitted, &highpass, 48000)[..out.len()]);
}

#[test]
fn a_return_connected_to_an_existing_voice_fades_in_without_restarting_its_clock() {
    let mut state = ZoneSendState::default();
    assert_eq!(state.connection_gain(0.5, 1, false), 0.5);
    // A new return reconnects this running voice; its gain starts at silence.
    assert_eq!(state.connection_gain(0.5, 2, true), 0.0);
    let gains: Vec<_> = (0..64)
        .map(|_| state.connection_gain(0.5, 2, true))
        .collect();
    assert!(gains[0] > 0.0 && gains[31] > 0.2 && gains[31] < 0.3);
    assert_eq!(gains[63], 0.5);
    // A source's own live bypass changes the same connection instead of replacing it.
    assert_eq!(state.connection_gain(0.0, 2, true), 0.5);
}

#[test]
fn a_new_return_fades_in_for_a_playing_voice_whose_gain_changes_in_the_same_block() {
    let zone = |id| {
        let mut zone = component(id, filter_kind::REVERB, 0);
        // Dry level 0 mB and no room: the return outputs exactly its send.
        zone.reverb[0] = 0.0;
        zone.reverb[1] = -10000.0;
        zone
    };
    let mut m = Mixer::new(MixerConfig::default());
    m.add_clip(1, stereo_tone(48000));
    m.update_zone(&zone(1), false);
    let source = |m: &mut Mixer, volume| {
        source_with(m, 7, 1, |p| {
            p.flags = source_flags::ZONE_VOICE_SEND | source_flags::SPATIAL_STEREO;
            p.reverb_zone_mix = 1.0;
            p.volume = volume;
        })
    };
    source(&mut m, 1.0);
    play(&mut m, 7, command::PLAY, 0.0);
    let mut out = vec![0.0; 2 * 1024];
    m.render(&mut out, 2);
    assert!(m.zone_input.iter().any(|sample| *sample != 0.0));
    // The voice's own gain changes while a new return connects it.
    source(&mut m, 0.5);
    m.update_zone(&zone(2), false);
    let mut block = vec![0.0; 2 * BLOCK];
    m.render(&mut block, 2);
    assert_eq!(m.zone_input[..2], [0.0, 0.0]);
    assert!(m.zone_input[2 * 64..].iter().any(|sample| *sample != 0.0));
}

#[test]
fn bypassed_generator_gain_is_independent_of_device_period_and_skips_components() {
    extern "C" fn generate(kind: i32, _: u64, data: *mut f32, frames: i32, channels: i32, _: i64) {
        if kind == callback::SOURCE_FILTER {
            unsafe { std::slice::from_raw_parts_mut(data, (frames * channels) as usize) }
                .fill(0.125);
        }
    }
    let render = |period: usize| {
        let mut mixer = Mixer::new(MixerConfig::default());
        mixer.set_callback(Some(generate));
        source_with(&mut mixer, 7, 0, |p| {
            p.flags =
                source_flags::FILTER | source_flags::SPATIAL_STEREO | source_flags::BYPASS_EFFECTS;
            p.volume = 0.25;
            p.filters = vec![component(
                1,
                filter_kind::DISTORTION,
                filter_stage::AFTER_SCRIPTS,
            )];
        });
        play(&mut mixer, 7, command::PLAY, 0.0);
        let mut out = vec![0.0; 2048 * 2];
        for chunk in out.chunks_mut(period * 2) {
            mixer.render(chunk, 2);
        }
        out
    };
    let expected = render(1024);
    assert_eq!(expected[0], 0.0);
    assert_eq!(expected[2], 0.125 * 0.25 / 64.0);
    assert!(expected[64 * 2..].iter().all(|sample| *sample == 0.03125));
    for period in [74, 255, 257, 1300] {
        assert_eq!(render(period), expected);
    }
}

#[test]
fn a_bypassed_scripted_clip_keeps_dry_audio_and_a_separate_generated_return() {
    use std::cell::Cell;
    thread_local! { static SILENT: Cell<bool> = const { Cell::new(true) }; }
    extern "C" fn script(kind: i32, _: u64, data: *mut f32, frames: i32, channels: i32, _: i64) {
        if kind != callback::SOURCE_FILTER {
            return;
        }
        let samples = unsafe { std::slice::from_raw_parts_mut(data, (frames * channels) as usize) };
        SILENT.with(|silent| silent.set(silent.get() && samples.iter().all(|x| *x == 0.0)));
        for sample in samples {
            *sample = 0.03125;
        }
    }
    let filters = [AudioFilterDescriptor {
        cutoff: 0.4,
        ..component(1, filter_kind::DISTORTION, filter_stage::AFTER_SCRIPTS)
    }];
    let dry = render_source(&[], 0, stereo_tone(8192), 2048);
    let mut mixer = Mixer::new(MixerConfig::default());
    mixer.add_clip(1, stereo_tone(8192));
    mixer.set_callback(Some(script));
    source_with(&mut mixer, 7, 1, |p| {
        p.flags =
            source_flags::FILTER | source_flags::BYPASS_EFFECTS | source_flags::SPATIAL_STEREO;
        p.filters = filters.to_vec();
    });
    play(&mut mixer, 7, command::PLAY, 0.0);
    let mut output = vec![0.0; dry.len()];
    mixer.render(&mut output, 2);
    let generated = through(&vec![0.03125; output.len()], &filters, 48000);
    assert!(SILENT.with(Cell::get));
    for ((actual, dry), generated) in output.iter().zip(dry).zip(generated) {
        assert_eq!(*actual, dry + generated);
    }
    // A larger device buffer after reconfiguration keeps room for the bypassed dry route.
    mixer
        .reconfigure(MixerConfig {
            buffer_size: 4096,
            ..MixerConfig::default()
        })
        .unwrap();
    play(&mut mixer, 7, command::PLAY, 0.0);
    let mut larger = vec![0.0; 2 * 8192];
    mixer.render(&mut larger, 2);
    assert!(larger.iter().any(|sample| *sample != 0.0));
}

#[test]
fn inactive_components_silence_units_above_them_and_a_last_active_one_runs_on_silence() {
    use std::cell::Cell;
    thread_local! { static CALLS: Cell<u32> = const { Cell::new(0) }; }
    extern "C" fn script(kind: i32, _: u64, data: *mut f32, frames: i32, channels: i32, _: i64) {
        if kind != callback::SOURCE_FILTER {
            return;
        }
        CALLS.with(|calls| calls.set(calls.get() + 1));
        unsafe { std::slice::from_raw_parts_mut(data, (frames * channels) as usize) }.fill(0.03125);
    }
    let filters = [AudioFilterDescriptor {
        cutoff: 0.4,
        ..component(1, filter_kind::DISTORTION, filter_stage::AFTER_SCRIPTS)
    }];
    let dry = render_source(&[], 0, stereo_tone(8192), 2048);
    let render = |extra: u32| {
        CALLS.with(|calls| calls.set(0));
        let mut mixer = Mixer::new(MixerConfig::default());
        mixer.add_clip(1, stereo_tone(8192));
        mixer.set_callback(Some(script));
        source_with(&mut mixer, 7, 1, |p| {
            p.flags = source_flags::FILTER
                | source_flags::BYPASS_EFFECTS
                | source_flags::SPATIAL_STEREO
                | source_flags::COMPONENTS_INACTIVE
                | extra;
            p.filters = filters.to_vec();
        });
        play(&mut mixer, 7, command::PLAY, 0.0);
        let mut output = vec![0.0; dry.len()];
        mixer.render(&mut output, 2);
        (output, CALLS.with(Cell::get))
    };
    // The inactive component below the script silences it: only the dry voice remains.
    let (output, calls) = render(0);
    assert_eq!(calls, 0);
    assert_eq!(output, dry);
    // A last component left active reads the script, which runs on silence.
    let (output, calls) = render(source_flags::LAST_COMPONENT_ACTIVE);
    assert!(calls > 0);
    let generated = through(&vec![0.03125; output.len()], &filters, 48000);
    for ((actual, dry), generated) in output.iter().zip(&dry).zip(generated) {
        assert_eq!(*actual, dry + generated);
    }
}

#[test]
fn a_bypassed_source_without_components_renders_its_dry_voice() {
    let dry = render_source(&[], 0, stereo_tone(8192), 2048);
    for extra in [
        0,
        source_flags::COMPONENTS_INACTIVE,
        source_flags::COMPONENTS_INACTIVE | source_flags::LAST_COMPONENT_ACTIVE,
    ] {
        let mut mixer = Mixer::new(MixerConfig::default());
        mixer.add_clip(1, stereo_tone(8192));
        source_with(&mut mixer, 7, 1, |p| {
            p.flags = source_flags::BYPASS_EFFECTS | source_flags::SPATIAL_STEREO | extra;
        });
        play(&mut mixer, 7, command::PLAY, 0.0);
        let mut output = vec![0.0; dry.len()];
        mixer.render(&mut output, 2);
        assert_eq!(output, dry, "{extra}");
    }
}

#[test]
fn stop_and_play_in_one_update_keep_component_histories() {
    let echo = [AudioFilterDescriptor {
        delay: 30.0,
        ..component(1, filter_kind::ECHO, filter_stage::BEFORE_SCRIPTS)
    }];
    let render = |restart: bool| {
        let mut mixer = Mixer::new(MixerConfig::default());
        mixer.add_clip(1, impulse_clip(4096));
        source_with(&mut mixer, 7, 1, |p| p.filters = echo.to_vec());
        play(&mut mixer, 7, command::PLAY, 0.0);
        let mut first = vec![0.0; 2 * 1024];
        mixer.render(&mut first, 2);
        if restart {
            play(&mut mixer, 7, command::STOP, 0.0);
            play(&mut mixer, 7, command::PLAY, 0.0);
        }
        let mut second = vec![0.0; 2 * 1024];
        mixer.render(&mut second, 2);
        (first, second)
    };
    let (first, _) = render(false);
    let (_, restarted) = render(true);
    // The restarted voice is the same impulse, now joined by the echo of the first one.
    assert!(
        restarted
            .iter()
            .zip(&first)
            .any(|(restarted, fresh)| (restarted - fresh).abs() > 1e-6)
    );
    assert_eq!(restarted[..2], first[..2]);
}

#[test]
fn malformed_filter_descriptors_are_refused_and_keep_the_previous_chain() {
    let valid = components();
    let refused = |p: &AudioSourcePacket| -> String {
        let params = unsafe { SourceParams::from_packet(p) };
        assert!(params.filters.is_empty());
        params.filters_rejected.expect("refused")
    };
    let mut negative = packet(1, 0, &valid);
    negative.filter_count = -1;
    assert!(refused(&negative).contains("outside"));
    let many: Vec<_> = (0..65)
        .map(|id| component(id, filter_kind::LOWPASS, 0))
        .collect();
    assert!(refused(&packet(1, 0, &many)).contains("outside"));
    let mut null = packet(1, 0, &valid);
    null.filters = std::ptr::null();
    assert!(refused(&null).contains("null"));
    let storage = vec![0u64; 16];
    let mut misaligned = packet(1, 0, &valid[..1]);
    misaligned.filters =
        unsafe { (storage.as_ptr() as *const u8).add(4) } as *const AudioFilterDescriptor;
    assert!(refused(&misaligned).contains("misaligned"));
    for kind in [0, filter_kind::CHORUS + 1, -1] {
        assert!(refused(&packet(1, 0, &[component(1, kind, 0)])).contains("kind"));
    }
    let distortion = [component(1, filter_kind::DISTORTION, 0)];
    assert_eq!(
        unsafe { SourceParams::from_packet(&packet(1, 0, &distortion)) }
            .filters
            .len(),
        1
    );
    assert!(refused(&packet(1, 0, &[component(1, filter_kind::ECHO, 4)])).contains("stage"));
    let mut reverb = component(1, filter_kind::REVERB, 0);
    reverb.reverb[3] = f32::NAN;
    assert!(refused(&packet(1, 0, &[reverb])).contains("finite"));
    for bad in [f32::NAN, f32::INFINITY] {
        let lowpass = AudioFilterDescriptor {
            cutoff: bad,
            ..component(1, filter_kind::LOWPASS, 0)
        };
        assert!(refused(&packet(1, 0, &[lowpass])).contains("finite"));
        let echo = AudioFilterDescriptor {
            delay: bad,
            ..component(1, filter_kind::ECHO, 0)
        };
        assert!(refused(&packet(1, 0, &[echo])).contains("finite"));
    }
    let twice = [
        component(5, filter_kind::LOWPASS, 0),
        component(5, filter_kind::ECHO, 0),
    ];
    assert!(refused(&packet(1, 0, &twice)).contains("duplicate"));
    // A clipless generator plays its first script; nothing may sit above it.
    // Packet pointers borrow these arrays through both decoding calls.
    let generator_filters = [component(1, filter_kind::LOWPASS, 0)];
    let generator = packet(0, source_flags::FILTER, &generator_filters);
    assert!(refused(&generator).contains("generator"));
    let below_filters = [component(
        1,
        filter_kind::LOWPASS,
        filter_stage::AFTER_SCRIPTS,
    )];
    let below = packet(0, source_flags::FILTER, &below_filters);
    assert!(
        unsafe { SourceParams::from_packet(&below) }
            .filters_rejected
            .is_none()
    );
    // The resource bound itself is accepted.
    let most: Vec<_> = (0..64)
        .map(|id| component(id, filter_kind::LOWPASS, 0))
        .collect();
    assert_eq!(
        unsafe { SourceParams::from_packet(&packet(1, 0, &most)) }
            .filters
            .len(),
        64
    );

    // A refused packet still updates the source, and its chain stays as it was.
    let mut m = Mixer::new(MixerConfig::default());
    m.update_source(7, unsafe {
        SourceParams::from_packet(&packet(1, 0, &valid))
    });
    let mut bad = packet(1, 0, &valid);
    bad.filter_count = -1;
    bad.volume = 0.25;
    m.update_source(7, unsafe { SourceParams::from_packet(&bad) });
    let source = m.source(7).unwrap();
    assert_eq!(source.params.volume, 0.25);
    assert_eq!(source.params.filters, valid);
    assert_eq!(source.params.filters_rejected, None);
    assert_eq!(source.chain.filters.len(), 3);
}

#[test]
fn echo_components_beyond_the_history_bound_fail_without_replacing_the_chain() {
    let mut m = Mixer::new(MixerConfig {
        sample_rate: i32::MAX as u32,
        ..Default::default()
    });
    let echo = [AudioFilterDescriptor {
        delay: 5000.0,
        ..component(1, filter_kind::ECHO, 0)
    }];
    source_with(&mut m, 7, 1, |p| p.filters = echo.to_vec());
    assert!(m.source(7).unwrap().params.filters.is_empty());
    assert!(m.source(7).unwrap().chain.filters.is_empty());

    let mut m = Mixer::new(MixerConfig::default());
    source_with(&mut m, 7, 1, |p| p.filters = echo.to_vec());
    let before = m.config;
    let error = m
        .reconfigure(MixerConfig {
            sample_rate: i32::MAX as u32,
            ..before
        })
        .unwrap_err();
    assert!(error.to_string().contains("8 MiB"));
    assert_eq!(m.config, before);
    assert_eq!(m.source(7).unwrap().params.filters, echo);
}

#[test]
fn a_new_output_rate_restarts_the_components_at_that_rate() {
    let clip = || Clip::new(2, 44100, stereo_tone(8192).samples);
    let fresh = {
        let mut m = Mixer::new(MixerConfig {
            sample_rate: 44100,
            ..Default::default()
        });
        m.add_clip(1, clip());
        source_with(&mut m, 7, 1, |p| p.filters = components());
        play(&mut m, 7, command::PLAY, 0.0);
        let mut out = vec![0.0; 2048 * 2];
        m.render(&mut out, 2);
        out
    };
    let mut m = Mixer::new(MixerConfig::default());
    m.add_clip(1, clip());
    source_with(&mut m, 7, 1, |p| p.filters = components());
    play(&mut m, 7, command::PLAY, 0.0);
    let mut out = vec![0.0; 2048 * 2];
    m.render(&mut out, 2);
    m.reconfigure(MixerConfig {
        sample_rate: 44100,
        ..m.config
    })
    .unwrap();
    play(&mut m, 7, command::PLAY, 0.0);
    m.render(&mut out, 2);
    assert_eq!(out, fresh);
}

#[test]
fn stream_completion_notifies_tokens_and_restores_seek_in_measured_family() {
    use std::cell::RefCell;
    thread_local! {
        static EVENTS: RefCell<Vec<(i32, u64, i64)>> = const { RefCell::new(Vec::new()) };
    }
    extern "C" fn record_cb(
        kind: i32,
        handle: u64,
        data: *mut f32,
        frames: i32,
        channels: i32,
        arg: i64,
    ) {
        if kind == callback::PCM_READ && !data.is_null() && frames > 0 && channels > 0 {
            let slice =
                unsafe { std::slice::from_raw_parts_mut(data, (frames * channels) as usize) };
            slice.fill(0.25);
            return;
        }
        if kind == callback::STREAM_VOICE_COMPLETED {
            EVENTS.with(|e| e.borrow_mut().push((kind, handle, arg)));
        }
    }
    EVENTS.with(|e| e.borrow_mut().clear());

    let mut m = Mixer::new(MixerConfig::default());
    m.defer_voice_submission = true;
    m.output_rules = unbound_compat::AudioOutputRules::for_version(
        unbound_compat::UnityVersion::new(6000, 0, 71),
    );
    m.set_callback(Some(record_cb));
    m.add_clip(1, Clip::new(2, 48000, vec![0.125; 36000 * 2]));
    m.add_clip(
        2,
        Clip {
            channels: 1,
            rate: 48000,
            frames: 11265,
            samples: Vec::new(),
            stream: true,
            provider: None,
            ambisonic: false,
            disallows_negative_pitch: false,
        },
    );
    source_with(&mut m, 7, 1, |_| {});

    // Main voice seek before play -> completes at b3 (36000), next update restores seek and fires token.
    m.command(
        7,
        &AudioSourceCommand {
            kind: command::SEEK,
            time: 31904.0,
            ..Default::default()
        },
    );
    m.command(
        7,
        &AudioSourceCommand {
            kind: command::PLAY,
            stream_token: 42,
            ..Default::default()
        },
    );
    m.update_suspension();
    let mut out = vec![0.0; 1024 * 2];
    for _ in 0..3 {
        m.render(&mut out, 2);
        m.update_suspension();
    }
    assert_eq!(m.source_state(7).main, voice_state::PLAYING);
    assert_eq!(m.source_state(7).position, 34976.0);
    // Completing render (b3): reports final clip position and active channel before update.
    m.render(&mut out, 2);
    assert_eq!(m.source_state(7).main, voice_state::NONE);
    assert_eq!(m.source_state(7).has_channel, 1);
    assert_eq!(m.source_state(7).position, 36000.0);
    assert!(EVENTS.with(|e| e.borrow().is_empty()));
    // Following audio update: retires channel, restores saved seek position and emits token once.
    m.update_suspension();
    assert_eq!(m.source_state(7).has_channel, 0);
    assert_eq!(m.source_state(7).position, 31904.0);
    assert_eq!(
        EVENTS.with(|e| e.borrow().clone()),
        vec![(callback::STREAM_VOICE_COMPLETED, 7, 42)]
    );
    // A second update does not emit a duplicate completion notification.
    m.update_suspension();
    assert_eq!(EVENTS.with(|e| e.borrow().len()), 1);

    // Stop clears saved seek position.
    m.command(
        7,
        &AudioSourceCommand {
            kind: command::STOP,
            ..Default::default()
        },
    );
    assert_eq!(m.source_state(7).position, 0.0);

    // PlayOneShot keeps one_shots == 1 for one extra frontier period after token release.
    EVENTS.with(|e| e.borrow_mut().clear());
    m.command(
        7,
        &AudioSourceCommand {
            kind: command::PLAY_ONE_SHOT,
            clip: 1,
            volume_scale: 1.0,
            stream_token: 99,
            ..Default::default()
        },
    );
    m.update_suspension();
    for _ in 0..36 {
        m.render(&mut out, 2);
        if m.source_state(7).one_shots == 1 && EVENTS.with(|e| !e.borrow().is_empty()) {
            break;
        }
        m.update_suspension();
    }
    // After b35 + update (b36 pre): token released while one_shots is still 1.
    assert_eq!(
        EVENTS.with(|e| e.borrow().clone()),
        vec![(callback::STREAM_VOICE_COMPLETED, 7, 99)]
    );
    assert_eq!(m.source_state(7).one_shots, 1);
    // After b36 + update (b37 pre): one_shots retires to 0 without duplicate token.
    m.render(&mut out, 2);
    m.update_suspension();
    assert_eq!(m.source_state(7).one_shots, 0);
    assert_eq!(EVENTS.with(|e| e.borrow().len()), 1);

    // Script-created streamed clip (origin > 0) reports clip.frames at completion and restores seek.
    source_with(&mut m, 8, 2, |_| {});
    m.command(
        8,
        &AudioSourceCommand {
            kind: command::SEEK,
            time: 4096.0,
            ..Default::default()
        },
    );
    m.command(
        8,
        &AudioSourceCommand {
            kind: command::PLAY,
            ..Default::default()
        },
    );
    m.update_suspension();
    for _ in 0..7 {
        m.render(&mut out, 2);
        m.update_suspension();
    }
    assert_eq!(m.source_state(8).main, voice_state::PLAYING);
    assert_eq!(m.source_state(8).position, 11264.0);
    m.render(&mut out, 2);
    assert_eq!(m.source_state(8).main, voice_state::NONE);
    assert_eq!(m.source_state(8).position, 11265.0);
    m.update_suspension();
    assert_eq!(m.source_state(8).position, 4096.0);

    // Unmeasured family (6000.3.0) retains zero-reset and legacy script-stream completion position.
    let mut legacy = Mixer::new(MixerConfig::default());
    legacy.defer_voice_submission = true;
    legacy.output_rules = unbound_compat::AudioOutputRules::for_version(
        unbound_compat::UnityVersion::new(6000, 3, 0),
    );
    legacy.set_callback(Some(record_cb));
    legacy.add_clip(1, Clip::new(2, 48000, vec![0.125; 36000 * 2]));
    legacy.add_clip(
        2,
        Clip {
            channels: 1,
            rate: 48000,
            frames: 11265,
            samples: Vec::new(),
            stream: true,
            provider: None,
            ambisonic: false,
            disallows_negative_pitch: false,
        },
    );
    source_with(&mut legacy, 7, 1, |_| {});
    legacy.command(
        7,
        &AudioSourceCommand {
            kind: command::SEEK,
            time: 31904.0,
            ..Default::default()
        },
    );
    legacy.command(
        7,
        &AudioSourceCommand {
            kind: command::PLAY,
            ..Default::default()
        },
    );
    legacy.update_suspension();
    for _ in 0..4 {
        legacy.render(&mut out, 2);
        legacy.update_suspension();
    }
    assert_eq!(legacy.source_state(7).main, voice_state::NONE);
    assert_eq!(legacy.source_state(7).position, 0.0);

    source_with(&mut legacy, 8, 2, |_| {});
    legacy.command(
        8,
        &AudioSourceCommand {
            kind: command::SEEK,
            time: 4096.0,
            ..Default::default()
        },
    );
    legacy.command(
        8,
        &AudioSourceCommand {
            kind: command::PLAY,
            ..Default::default()
        },
    );
    legacy.update_suspension();
    for _ in 0..7 {
        legacy.render(&mut out, 2);
        legacy.update_suspension();
    }
    legacy.render(&mut out, 2);
    assert_eq!(legacy.source_state(8).main, voice_state::NONE);
    assert_eq!(legacy.source_state(8).position, 7169.0);

    // Concurrent burst of 8 short one-shots completes without render or update reallocation.
    EVENTS.with(|e| e.borrow_mut().clear());
    m.add_clip(3, Clip::new(2, 48000, vec![0.125; 512 * 2]));
    source_with(&mut m, 9, 3, |_| {});
    for token in 200..208 {
        m.command(
            9,
            &AudioSourceCommand {
                kind: command::PLAY_ONE_SHOT,
                clip: 3,
                volume_scale: 1.0,
                stream_token: token,
                ..Default::default()
            },
        );
    }
    let shots_cap = m.sources.get(&9).unwrap().completed_shots.capacity();
    let tokens_cap = m.completed_stream_tokens.capacity();
    assert!(shots_cap >= 8);
    assert!(tokens_cap >= 8);
    m.update_suspension();
    m.render(&mut out, 2);
    assert_eq!(
        m.sources.get(&9).unwrap().completed_shots.capacity(),
        shots_cap
    );
    m.update_suspension();
    assert_eq!(m.completed_stream_tokens.capacity(), tokens_cap);
    assert_eq!(EVENTS.with(|e| e.borrow().len()), 8);
    assert_eq!(m.tracked_stream_tokens, 0);

    // Live multichannel rejection in Prologic spatial mode retires active stream tokens.
    EVENTS.with(|e| e.borrow_mut().clear());
    let mut prologic = Mixer::new(MixerConfig {
        speaker_mode: speaker_mode::PROLOGIC,
        ..Default::default()
    });
    prologic.defer_voice_submission = true;
    prologic.output_rules = unbound_compat::AudioOutputRules::for_version(
        unbound_compat::UnityVersion::new(6000, 0, 71),
    );
    prologic.set_callback(Some(record_cb));
    prologic.add_clip(10, Clip::new(4, 48000, vec![0.25; 4096 * 4]));
    source_with(&mut prologic, 11, 10, |p| p.spatial_blend = 0.0);
    assert!(prologic.command(
        11,
        &AudioSourceCommand {
            kind: command::PLAY,
            stream_token: 301,
            ..Default::default()
        }
    ));
    assert!(prologic.command(
        11,
        &AudioSourceCommand {
            kind: command::PLAY_ONE_SHOT,
            clip: 10,
            volume_scale: 1.0,
            stream_token: 302,
            ..Default::default()
        }
    ));
    // Switching to 3D rejects both 4-channel voices in Prologic and retires both tokens.
    let status = prologic.update_source(
        11,
        SourceParams {
            clip: 10,
            spatial_blend: 1.0,
            ..Default::default()
        },
    );
    assert_eq!(status, INPUT_UNSUPPORTED);
    assert_eq!(
        EVENTS.with(|e| e.borrow().clone()),
        vec![
            (callback::STREAM_VOICE_COMPLETED, 11, 301),
            (callback::STREAM_VOICE_COMPLETED, 11, 302),
        ]
    );
    assert_eq!(prologic.tracked_stream_tokens, 0);

    // Unmeasured release preserves unclamped pending seek across clip replacement.
    legacy.add_clip(20, Clip::new(1, 48000, vec![0.25; 4096]));
    legacy.add_clip(21, Clip::new(1, 48000, vec![0.25; 1000]));
    source_with(&mut legacy, 22, 20, |_| {});
    legacy.command(
        22,
        &AudioSourceCommand {
            kind: command::SEEK,
            time: 3000.0,
            ..Default::default()
        },
    );
    source_with(&mut legacy, 22, 21, |_| {});
    legacy.command(
        22,
        &AudioSourceCommand {
            kind: command::PLAY,
            ..Default::default()
        },
    );
    assert_eq!(legacy.source_state(22).position, 3000.0);

    // Negative pitch on a compressed clip stalls silently at 0 while PCM plays backward.
    let mut comp = Clip::new(1, 48000, vec![0.5; 4096]);
    comp.disallows_negative_pitch = true;
    m.add_clip(12, comp);
    m.add_clip(13, Clip::new(1, 48000, vec![0.5; 4096]));
    source_with(&mut m, 14, 13, |p| p.pitch = -2.0);
    m.command(
        14,
        &AudioSourceCommand {
            kind: command::PLAY_ONE_SHOT,
            clip: 12,
            volume_scale: 1.0,
            ..Default::default()
        },
    );
    m.update_suspension();
    out.fill(0.0);
    m.render(&mut out, 2);
    assert!(out.iter().all(|&s| s == 0.0));
    assert_eq!(m.source_state(14).one_shots, 1);
}

#[test]
fn fast_virtual_advance_matches_full_mix_across_cursor_loops_negative_pitch_pause_end_and_handoff()
{
    let build = |discard_output: bool| {
        let mut m = Mixer::new(MixerConfig {
            sample_rate: 48_000,
            buffer_size: 1024,
            real_voices: 4,
            virtual_voices: 32,
            ..MixerConfig::default()
        });
        m.discard_output = discard_output;
        m.defer_voice_submission = true;
        m.output_rules.stream_completion = true;

        let mut master = filter_group(100, 0, "Attenuation");
        master.mixer = 100;
        master.effects[0].gain = 0.75;
        master.effects[0].gain_immediate = true;
        m.configure_group(master).unwrap();

        let mut sfx = filter_group(101, 100, "Attenuation");
        sfx.mixer = 100;
        sfx.effects[0].gain = 0.5;
        sfx.effects[0].gain_ramp_measured = true;
        sfx.effects[0].gain_immediate = false;
        m.configure_group(sfx).unwrap();

        // Distinct non-trivial waveforms so virtual-to-real PCM handoff catches any phase drift.
        let wave = |frames: usize, rate: u32, freq: f32| {
            let pcm: Vec<f32> = (0..frames)
                .flat_map(|i| {
                    let s = (i as f32 * freq * std::f32::consts::TAU / rate as f32).sin() * 0.5;
                    [s, -s * 0.75]
                })
                .collect();
            Clip::new(2, rate, pcm)
        };
        m.add_clip(1, wave(12_000, 48_000, 440.0));
        m.add_clip(2, wave(4_000, 48_000, 660.0));
        m.add_clip(3, wave(8_000, 44_100, 330.0));
        m.add_clip(4, wave(3_500, 48_000, 520.0));

        // 1: looping positive integer pitch, routed through Attenuation group
        source_with(&mut m, 1, 1, |p| {
            p.group = 101;
            p.flags = source_flags::LOOP | source_flags::SPATIAL_STEREO;
        });
        // 2: non-looping clip finishing mid-advance
        source_with(&mut m, 2, 2, |p| {
            p.group = 101;
            p.flags = source_flags::SPATIAL_STEREO;
        });
        // 3: negative pitch looping (starts at clip.frames and wraps backwards)
        source_with(&mut m, 3, 1, |p| {
            p.group = 100;
            p.pitch = -1.0;
            p.flags = source_flags::LOOP | source_flags::SPATIAL_STEREO;
        });
        // 4: negative pitch non-looping (starts at clip.frames and stops at 0)
        source_with(&mut m, 4, 4, |p| {
            p.group = 100;
            p.pitch = -1.0;
            p.flags = source_flags::SPATIAL_STEREO;
        });
        // 5: scheduled start + scheduled end (virtual voice due to priority)
        source_with(&mut m, 5, 1, |p| {
            p.group = 100;
            p.priority = 200;
            p.flags = source_flags::LOOP | source_flags::SPATIAL_STEREO;
        });
        // 6: mismatched sample rate + fractional pitch looping (virtual voice)
        source_with(&mut m, 6, 3, |p| {
            p.group = 101;
            p.priority = 210;
            p.pitch = 1.25;
            p.flags = source_flags::LOOP
                | source_flags::SPATIAL_STEREO
                | source_flags::DECODED_RESAMPLING;
        });
        // 7: zero pitch
        source_with(&mut m, 7, 1, |p| {
            p.group = 100;
            p.priority = 220;
            p.pitch = 0.0;
            p.flags = source_flags::SPATIAL_STEREO;
        });
        // 8: pause/unpause source with a one-shot
        source_with(&mut m, 8, 1, |p| {
            p.group = 101;
            p.priority = 10;
            p.flags = source_flags::LOOP | source_flags::SPATIAL_STEREO;
        });

        for h in [1, 2, 3, 4, 7, 8] {
            play(&mut m, h, command::PLAY, 0.0);
        }
        play(&mut m, 5, command::PLAY, 2048.0 / 48_000.0);
        m.command(
            5,
            &AudioSourceCommand {
                kind: command::SET_SCHEDULED_END,
                time: 5120.0 / 48_000.0,
                ..Default::default()
            },
        );
        play(&mut m, 6, command::PLAY, 0.0);
        m.command(
            8,
            &AudioSourceCommand {
                kind: command::PLAY_ONE_SHOT,
                clip: 2,
                volume_scale: 0.5,
                ..Default::default()
            },
        );
        m.update_suspension();
        m
    };

    let mut reference = build(false);
    let mut fast = build(true);
    assert!(!fast.needs_mix());

    // Step 1: advance 3072 frames (12 BLOCKs); sources 2 and 4 are still playing, 5 just started.
    reference.advance(3072);
    fast.advance_virtual(3072);
    reference.update_suspension();
    fast.update_suspension();

    // Pause source 8 and change attenuation gain on group 101 to verify ramp parity.
    for m in [&mut reference, &mut fast] {
        m.command(
            8,
            &AudioSourceCommand {
                kind: command::PAUSE,
                ..Default::default()
            },
        );
        let mut sfx = filter_group(101, 100, "Attenuation");
        sfx.mixer = 100;
        sfx.effects[0].gain = 0.25;
        sfx.effects[0].gain_ramp_measured = true;
        sfx.effects[0].gain_immediate = false;
        m.configure_group(sfx).unwrap();
    }

    // Step 2: advance 6144 frames; sources 2, 4, 5, and one-shot finish, 6 wraps, 8 stays paused.
    reference.advance(6144);
    fast.advance_virtual(6144);
    reference.update_suspension();
    fast.update_suspension();

    // Unpause source 8 and advance another 2048 frames.
    for m in [&mut reference, &mut fast] {
        m.command(
            8,
            &AudioSourceCommand {
                kind: command::UNPAUSE,
                ..Default::default()
            },
        );
    }
    reference.advance(2048);
    fast.advance_virtual(2048);
    reference.update_suspension();
    fast.update_suspension();

    assert_eq!(fast.frames(), reference.frames());
    for handle in 1..=8 {
        let a = reference.source_state(handle);
        let b = fast.source_state(handle);
        assert_eq!(b.main, a.main, "source {handle} main state");
        assert_eq!(b.one_shots, a.one_shots, "source {handle} one_shots");
        assert_eq!(b.is_virtual, a.is_virtual, "source {handle} is_virtual");
        assert_eq!(b.has_channel, a.has_channel, "source {handle} has_channel");
        assert!(
            (b.position - a.position).abs() < 1e-9,
            "source {handle} position: fast={} ref={}",
            b.position,
            a.position
        );
    }
    assert_eq!(fast.source_state(2).main, voice_state::NONE);
    assert_eq!(fast.source_state(4).main, voice_state::NONE);
    assert_eq!(fast.source_state(5).main, voice_state::NONE);
    assert_eq!(fast.source_state(8).one_shots, 0);
    assert_eq!(fast.source_state(8).main, voice_state::PLAYING);

    // Virtual-to-real handoff: enable output on `fast` and render PCM from both mixers.
    fast.discard_output = false;
    let mut ref_pcm = vec![0.0f32; 2048 * 2];
    let mut fast_pcm = vec![0.0f32; 2048 * 2];
    reference.render(&mut ref_pcm, 2);
    fast.render(&mut fast_pcm, 2);
    assert!(fast_pcm.iter().any(|&v| v.abs() > 1e-3));
    for (i, (&r, &f)) in ref_pcm.iter().zip(&fast_pcm).enumerate() {
        assert!(
            (r - f).abs() <= 1e-5,
            "handoff sample {i} diverged: ref={r} fast={f}"
        );
    }
}

#[test]
fn virtual_voice_promotion_and_non_power_of_two_completion_frontier_match_full_mix() {
    let build = |discard_output: bool| {
        let mut m = Mixer::new(MixerConfig {
            sample_rate: 48_000,
            buffer_size: 480,
            real_voices: 1,
            virtual_voices: 8,
            ..MixerConfig::default()
        });
        m.discard_output = discard_output;
        m.defer_voice_submission = true;
        m.output_rules.stream_completion = true;
        m.add_clip(1, Clip::new(1, 48_000, vec![0.25; 600]));
        m.add_clip(2, Clip::new(1, 48_000, vec![0.5; 4000]));
        source_with(&mut m, 10, 1, |p| p.priority = 1);
        source_with(&mut m, 11, 2, |p| {
            p.priority = 200;
            p.flags = source_flags::LOOP;
        });
        play(&mut m, 10, command::PLAY, 0.0);
        play(&mut m, 11, command::PLAY, 0.0);
        m.update_suspension();
        m
    };
    let mut reference = build(false);
    let mut fast = build(true);

    // Source 10 finishes at frame 600 inside [0, 960), promoting virtual source 11 to real.
    reference.advance(960);
    fast.advance_virtual(960);
    assert_eq!(fast.source_state(10).main, voice_state::NONE);
    assert_eq!(fast.source_state(11).is_virtual, 0);
    assert_eq!(
        fast.sources[&10].completed_main.map(|c| c.end),
        reference.sources[&10].completed_main.map(|c| c.end)
    );
    assert_eq!(
        fast.source_state(11).position,
        reference.source_state(11).position
    );
}

#[test]
fn advance_virtual_500_voices_scale_and_zero_allocations() {
    let mut m = Mixer::new(MixerConfig {
        sample_rate: 48_000,
        buffer_size: 1024,
        real_voices: 32,
        virtual_voices: 512,
        ..MixerConfig::default()
    });
    m.discard_output = true;
    let mut master = filter_group(100, 0, "Attenuation");
    master.mixer = 100;
    master.effects[0].gain = 1.0;
    master.effects[0].gain_immediate = true;
    m.configure_group(master).unwrap();
    for g in 1..14u64 {
        let mut child = filter_group(100 + g, 100, "Attenuation");
        child.mixer = 100;
        child.effects[0].gain = 0.8;
        child.effects[0].gain_immediate = true;
        m.configure_group(child).unwrap();
    }
    m.add_clip(1, Clip::new(2, 48_000, vec![0.25; 48_000 * 2]));
    for i in 1..=500u64 {
        source_with(&mut m, i, 1, |p| {
            p.group = 100 + (i % 14);
            p.priority = (i % 256) as i32;
            p.spatial_blend = 1.0;
            p.position = Vector3 {
                x: (i % 25) as f32 * 2.0,
                y: 0.0,
                z: (i / 25) as f32 * 2.0,
            };
            p.flags = source_flags::LOOP | source_flags::SPATIAL_STEREO;
        });
        play(&mut m, i, command::PLAY, 0.0);
    }
    m.update_suspension();
    // Warm one frame so any one-time scratch reserves settle.
    m.advance_virtual(3072);

    let start = std::time::Instant::now();
    crate::tests::allocations::start();
    for _ in 0..100 {
        m.advance_virtual(3072);
    }
    let allocs = crate::tests::allocations::finish();
    let elapsed = start.elapsed();

    assert_eq!(allocs, 0, "advance_virtual must not allocate");
    assert_eq!(m.frames(), 101 * 3072);
    let expected_pos = ((101 * 3072) % 48_000) as f64;
    assert_eq!(m.source_state(1).position, expected_pos);
    assert_eq!(m.source_state(500).position, expected_pos);
    let real_count = (1..=500u64)
        .filter(|&h| m.source_state(h).is_virtual == 0)
        .count();
    assert_eq!(real_count, 32);
    assert!(
        elapsed < std::time::Duration::from_millis(500),
        "100 frames of 500-voice advance_virtual(3072) took {elapsed:?}"
    );

    // Repeat with Unity's default auto-suspend mixer (enable_suspend = true, -80 dB threshold):
    // multi-window advances skip the steady prefix and mix only the final DSP window with 0 allocs.
    let mut root_spec = filter_group(100, 0, "Attenuation");
    root_spec.mixer = 100;
    root_spec.enable_suspend = true;
    root_spec.suspend_threshold = 0.0001;
    root_spec.effects[0].gain = 1.0;
    root_spec.effects[0].gain_immediate = true;
    m.configure_group(root_spec).unwrap();
    m.update_suspension();
    m.advance_virtual(3072);

    let susp_start = std::time::Instant::now();
    crate::tests::allocations::start();
    for _ in 0..100 {
        m.advance_virtual(3072);
    }
    let susp_allocs = crate::tests::allocations::finish();
    let susp_elapsed = susp_start.elapsed();
    assert_eq!(
        susp_allocs, 0,
        "suspendable advance_virtual must not allocate"
    );
    assert_eq!(m.group_nodes[&100].last_active, m.frames() - 1024);
    assert!(
        susp_elapsed < std::time::Duration::from_millis(500),
        "100 frames of 500-voice suspendable advance_virtual(3072) took {susp_elapsed:?}"
    );
}

#[test]
fn fast_virtual_advance_preserves_mixer_auto_suspension_and_mid_window_energy() {
    let make = |discard_output: bool| {
        let mut m = Mixer::new(MixerConfig {
            sample_rate: 48_000,
            buffer_size: 1024,
            real_voices: 4,
            virtual_voices: 16,
            ..MixerConfig::default()
        });
        m.discard_output = discard_output;
        m.defer_voice_submission = true;
        let mut root = filter_group(100, 0, "Attenuation");
        root.mixer = 100;
        root.enable_suspend = true;
        root.suspend_threshold = 0.0001;
        root.effects[0].gain = 1.0;
        root.effects[0].gain_immediate = true;
        m.configure_group(root).unwrap();
        m.add_clip(1, Clip::new(2, 48_000, vec![0.25; 15_000 * 2]));
        m.add_clip(2, Clip::new(2, 48_000, vec![0.0; 15_000 * 2]));
        m
    };

    // 1. Loud voice plays 0..15000 inside advance_virtual(20480): last_active matches full mix.
    let mut r1 = make(false);
    let mut f1 = make(true);
    for m in [&mut r1, &mut f1] {
        source_with(m, 1, 1, |p| p.group = 100);
        play(m, 1, command::PLAY, 0.0);
        m.update_suspension();
    }
    r1.advance(20 * 1024);
    f1.advance_virtual(20 * 1024);
    assert_eq!(
        f1.group_nodes[&100].last_active,
        r1.group_nodes[&100].last_active
    );
    assert_eq!(f1.group_nodes[&100].last_active, 14 * 1024);
    for _ in 0..40 {
        r1.advance(1024);
        f1.advance_virtual(1024);
        r1.update_suspension();
        f1.update_suspension();
        assert_eq!(
            f1.group_nodes[&100].suspended,
            r1.group_nodes[&100].suspended
        );
    }

    // 2. Loud looping voice advancing >1s without update_suspension, then Stop + update_suspension.
    let mut r2 = make(false);
    let mut f2 = make(true);
    for m in [&mut r2, &mut f2] {
        source_with(m, 1, 1, |p| {
            p.group = 100;
            p.flags = source_flags::LOOP;
        });
        play(m, 1, command::PLAY, 0.0);
        m.update_suspension();
    }
    for _ in 0..55 {
        r2.advance(1024);
        f2.advance_virtual(1024);
    }
    for m in [&mut r2, &mut f2] {
        m.command(
            1,
            &AudioSourceCommand {
                kind: command::STOP,
                ..Default::default()
            },
        );
        m.update_suspension();
    }
    assert_eq!(
        f2.group_nodes[&100].last_active,
        r2.group_nodes[&100].last_active
    );
    assert!(!f2.group_nodes[&100].suspended);
    assert_eq!(
        f2.group_nodes[&100].suspended,
        r2.group_nodes[&100].suspended
    );

    // 3. Silent clip advancing >1s without update_suspension, then Stop + update_suspension suspends.
    let mut r3 = make(false);
    let mut f3 = make(true);
    for m in [&mut r3, &mut f3] {
        source_with(m, 1, 2, |p| {
            p.group = 100;
            p.flags = source_flags::LOOP;
        });
        play(m, 1, command::PLAY, 0.0);
        m.update_suspension();
    }
    for _ in 0..55 {
        r3.advance(1024);
        f3.advance_virtual(1024);
    }
    for m in [&mut r3, &mut f3] {
        m.command(
            1,
            &AudioSourceCommand {
                kind: command::STOP,
                ..Default::default()
            },
        );
        m.update_suspension();
    }
    assert_eq!(
        f3.group_nodes[&100].last_active,
        r3.group_nodes[&100].last_active
    );
    assert!(f3.group_nodes[&100].suspended);
    assert_eq!(
        f3.group_nodes[&100].suspended,
        r3.group_nodes[&100].suspended
    );

    // 4a. Mid-window partial energy from prior non-discarded render is preserved across virtual
    // advance (source stopped after 512 frames).
    let mut r4 = make(false);
    let mut f4 = make(false);
    for m in [&mut r4, &mut f4] {
        source_with(m, 1, 1, |p| p.group = 100);
        play(m, 1, command::PLAY, 0.0);
        m.update_suspension();
        m.render(&mut vec![0.0; 512 * 2], 2);
        m.command(
            1,
            &AudioSourceCommand {
                kind: command::STOP,
                ..Default::default()
            },
        );
    }
    f4.discard_output = true;
    r4.advance(1024);
    f4.advance_virtual(1024);
    assert_eq!(
        f4.group_nodes[&100].last_active,
        r4.group_nodes[&100].last_active
    );
    assert_eq!(f4.group_nodes[&100].energy, r4.group_nodes[&100].energy);

    // 4b. Mid-window partial render while source keeps playing across 512..1536 preserves both
    // completed-window last_active and trailing partial-window energy bit-for-bit.
    let mut r4b = make(false);
    let mut f4b = make(false);
    for m in [&mut r4b, &mut f4b] {
        source_with(m, 1, 1, |p| p.group = 100);
        play(m, 1, command::PLAY, 0.0);
        m.update_suspension();
        m.render(&mut vec![0.0; 512 * 2], 2);
    }
    f4b.discard_output = true;
    r4b.advance(1024);
    f4b.advance_virtual(1024);
    assert_eq!(
        f4b.group_nodes[&100].last_active,
        r4b.group_nodes[&100].last_active
    );
    assert_eq!(f4b.group_nodes[&100].energy, r4b.group_nodes[&100].energy);
    assert!(f4b.group_nodes[&100].energy > 0.0);

    // 5. Nested mixers (child mixer routed into suspendable parent mixer) plus an unrelated
    // filtered source and constructive two-voice summation match full mix bit-for-bit.
    let mut r5 = make(false);
    let mut f5 = make(true);
    for m in [&mut r5, &mut f5] {
        let mut child = filter_group(200, 100, "Attenuation");
        child.mixer = 200;
        child.enable_suspend = false;
        child.suspend_threshold = 0.0;
        child.effects[0].gain = 1.0;
        child.effects[0].gain_immediate = true;
        m.configure_group(child).unwrap();
        // Each sub-threshold voice has amplitude 0.00008 (< 0.0001), sum is 0.00016 (> 0.0001).
        m.add_clip(3, Clip::new(2, 48_000, vec![0.00008; 4096 * 2]));
        source_with(m, 1, 3, |p| {
            p.group = 200;
            p.flags = source_flags::LOOP;
        });
        source_with(m, 2, 3, |p| {
            p.group = 200;
            p.flags = source_flags::LOOP;
        });
        // Unrelated source with KEEP_OUTPUT forces non-fast-path block rendering.
        source_with(m, 3, 2, |p| {
            p.group = 0;
            p.flags = source_flags::LOOP | source_flags::KEEP_OUTPUT;
        });
        play(m, 1, command::PLAY, 0.0);
        play(m, 2, command::PLAY, 0.0);
        play(m, 3, command::PLAY, 0.0);
        m.update_suspension();
    }
    r5.advance(4096);
    f5.advance_virtual(4096);
    assert_eq!(
        f5.group_nodes[&100].last_active,
        r5.group_nodes[&100].last_active
    );
    assert_eq!(f5.group_nodes[&100].last_active, 3072);
    assert_eq!(f5.group_nodes[&100].energy, r5.group_nodes[&100].energy);

    // 6. Idle suspendable root (no routed active voices, energy == 0) uses try_advance_fast
    // without mixing while advancing unrouted voices in O(1).
    let mut f6 = make(true);
    source_with(&mut f6, 1, 1, |p| {
        p.group = 0;
        p.flags = source_flags::LOOP;
    });
    play(&mut f6, 1, command::PLAY, 0.0);
    f6.update_suspension();
    f6.mixed_frames = 0;
    f6.advance_virtual(4096);
    assert_eq!(f6.mixed_frames, 0);
    assert_eq!(f6.group_nodes[&100].energy, 0.0);

    // 7. Speculative final-window skip confirms in 1 DSP window when final window is loud,
    // and rolls back cleanly to exact `last_active` when only an earlier window was loud.
    let mut r7 = make(false);
    let mut f7 = make(true);
    for m in [&mut r7, &mut f7] {
        let mut pulse = vec![0.0f32; 4096 * 2];
        for s in &mut pulse[..1024 * 2] {
            *s = 0.5;
        }
        m.add_clip(4, Clip::new(2, 48_000, pulse));
        source_with(m, 1, 4, |p| {
            p.group = 100;
            p.flags = source_flags::LOOP;
        });
        play(m, 1, command::PLAY, 0.0);
        m.update_suspension();
    }
    r7.advance(4096);
    f7.advance_virtual(4096);
    assert_eq!(
        f7.group_nodes[&100].last_active,
        r7.group_nodes[&100].last_active
    );
    assert_eq!(f7.group_nodes[&100].last_active, 0);
    assert_eq!(f7.source_state(1).position, r7.source_state(1).position);

    // Loud steady looping voice across 8 DSP windows skips prefix and mixes only the final
    // 1024-frame window (with 0 heap allocations).
    let mut r8 = make(false);
    let mut f8 = make(true);
    for m in [&mut r8, &mut f8] {
        source_with(m, 1, 1, |p| {
            p.group = 100;
            p.flags = source_flags::LOOP;
        });
        play(m, 1, command::PLAY, 0.0);
        m.update_suspension();
        // Warm one multi-window advance so scratch vectors are reserved.
        m.advance_virtual(2048);
    }
    f8.mixed_frames = 0;
    crate::tests::allocations::start();
    f8.advance_virtual(8 * 1024);
    let allocs = crate::tests::allocations::finish();
    r8.advance(8 * 1024);
    assert_eq!(allocs, 0);
    assert_eq!(f8.mixed_frames, 1024);
    assert_eq!(
        f8.group_nodes[&100].last_active,
        r8.group_nodes[&100].last_active
    );
    assert_eq!(f8.group_nodes[&100].energy, r8.group_nodes[&100].energy);
    assert_eq!(f8.source_state(1).position, r8.source_state(1).position);

    // 9. Reverse-started non-looping voice (`position == clip.frames`) switched to `pitch = 0`
    // alongside a suspendable mixer (both loud-confirm and silent-rollback sibling cases)
    // must match full render's completion frontier and voice state bit-for-bit.
    for sibling_clip in [1u64, 2u64] {
        let mut rr = make(false);
        let mut ff = make(true);
        for m in [&mut rr, &mut ff] {
            source_with(m, 1, 1, |p| {
                p.group = 100;
                p.pitch = -1.0;
            });
            play(m, 1, command::PLAY, 0.0);
            // Switch to pitch = 0 before advancing so `position == clip.frames` with `step == 0`.
            source_with(m, 1, 1, |p| {
                p.group = 100;
                p.pitch = 0.0;
            });
            source_with(m, 2, sibling_clip, |p| {
                p.group = 100;
                p.flags = source_flags::LOOP;
            });
            play(m, 2, command::PLAY, 0.0);
            m.update_suspension();
        }
        rr.advance(4096);
        ff.advance_virtual(4096);
        assert_eq!(ff.source_state(1), rr.source_state(1));
        assert_eq!(ff.source_state(2), rr.source_state(2));
        assert_eq!(
            ff.group_nodes[&100].last_active,
            rr.group_nodes[&100].last_active
        );
        assert_eq!(ff.sources[&1].completed_main, rr.sources[&1].completed_main);
    }

    // 10. Short DSP buffer (`buffer_size = 64 < BLOCK`) with unmeasured linear gain ramp
    // (`!SPATIAL_STEREO`) changing gain on a non-fresh voice must match full render bit-for-bit.
    let make_short = |discard_output: bool| {
        let mut m = Mixer::new(MixerConfig {
            sample_rate: 48_000,
            buffer_size: 64,
            real_voices: 4,
            virtual_voices: 8,
            ..MixerConfig::default()
        });
        m.discard_output = discard_output;
        let mut root = filter_group(100, 0, "Attenuation");
        root.mixer = 100;
        root.enable_suspend = true;
        root.suspend_threshold = 0.0001;
        root.effects[0].gain = 1.0;
        root.effects[0].gain_immediate = true;
        m.configure_group(root).unwrap();
        m.add_clip(1, Clip::new(2, 48_000, vec![0.00015; 4096 * 2]));
        source_with(&mut m, 1, 1, |p| {
            p.group = 100;
            p.volume = 0.0;
            p.flags = source_flags::LOOP;
        });
        play(&mut m, 1, command::PLAY, 0.0);
        m.update_suspension();
        // Advance one window so the voice is non-fresh at gain 0.0.
        m.advance(64);
        // Raise volume so a snapped gain at `last_w` would cross threshold, whereas the
        // 128-frame linear ramp from 0.0 -> 0.8 stays below threshold across [64, 128).
        source_with(&mut m, 1, 1, |p| {
            p.group = 100;
            p.volume = 0.8;
            p.flags = source_flags::LOOP;
        });
        m
    };
    let mut r10 = make_short(false);
    let mut f10 = make_short(true);
    r10.advance(128);
    f10.advance_virtual(128);
    assert_eq!(
        f10.group_nodes[&100].last_active,
        r10.group_nodes[&100].last_active
    );
    assert_eq!(f10.group_nodes[&100].energy, r10.group_nodes[&100].energy);
    assert_eq!(f10.source_state(1), r10.source_state(1));
}

#[test]
fn render_sources_virtual_fast_path_with_zone_and_promotion_matches_full_mix() {
    let build = |real_voices: usize| {
        let mut m = Mixer::new(MixerConfig {
            sample_rate: 48_000,
            buffer_size: 1024,
            real_voices,
            virtual_voices: 8,
            ..MixerConfig::default()
        });
        m.defer_voice_submission = true;
        m.update_zone(
            &AudioFilterDescriptor {
                id: 1,
                kind: filter_kind::REVERB,
                reverb: [
                    0.0, -1000.0, 0.0, 1.0, 0.5, -1000.0, 0.02, 0.0, 0.04, 100.0, 100.0, 5000.0,
                    0.0, 250.0,
                ],
                ..Default::default()
            },
            true,
        );
        m.add_clip(1, Clip::new(2, 48_000, vec![0.3; 1024 * 2]));
        let wave: Vec<f32> = (0..4096)
            .flat_map(|i| {
                let v = (i as f32 * 0.05).sin() * 0.4;
                [v, v * 0.5]
            })
            .collect();
        m.add_clip(2, Clip::new(2, 48_000, wave));
        source_with(&mut m, 10, 1, |p| {
            p.priority = 1;
            p.reverb_zone_mix = 1.0;
            p.flags = source_flags::SPATIAL_STEREO | source_flags::ZONE_VOICE_SEND;
        });
        source_with(&mut m, 11, 2, |p| {
            p.priority = 200;
            p.reverb_zone_mix = 1.0;
            p.flags =
                source_flags::LOOP | source_flags::SPATIAL_STEREO | source_flags::ZONE_VOICE_SEND;
        });
        play(&mut m, 10, command::PLAY, 0.0);
        play(&mut m, 11, command::PLAY, 0.0);
        m.update_suspension();
        m
    };

    // With real_voices = 1, source 11 is virtual during frames 0..1024 while source 10 plays
    // in the active reverb zone, then promotes to real once source 10 completes.
    let mut virtualized = build(1);
    let mut out1 = vec![0.0; 1024 * 2];
    virtualized.render(&mut out1, 2);
    assert_eq!(virtualized.source_state(10).main, voice_state::NONE);
    assert_eq!(virtualized.source_state(11).position, 1024.0);
    // After promotion, source 11 must invalidate zone_send.until and feed the reverb zone cleanly.
    let mut out2 = vec![0.0; 1024 * 2];
    virtualized.render(&mut out2, 2);
    assert_eq!(virtualized.source_state(11).is_virtual, 0);
    assert_eq!(virtualized.source_state(11).position, 2048.0);
    assert!(out2.iter().any(|&s| s.abs() > 0.05));
}

#[test]
fn unheard_voice_edge_cases_match_full_render() {
    let build = |discard_output: bool| {
        let mut m = Mixer::new(MixerConfig {
            sample_rate: 48_000,
            buffer_size: 1024,
            speaker_mode: speaker_mode::PROLOGIC,
            real_voices: 8,
            virtual_voices: 16,
            ..MixerConfig::default()
        });
        m.discard_output = discard_output;
        m.defer_voice_submission = true;
        m.output_rules.multichannel_voices = true;
        m.add_clip(1, Clip::new(2, 48_000, vec![0.25; 4096 * 2]));
        m.add_clip(2, Clip::new(2, 48_000, Vec::new()));
        m.add_clip(3, Clip::new(6, 48_000, vec![0.1; 1024 * 6]));

        // 1: end_at <= start_at (scheduled end before scheduled start)
        source_with(&mut m, 1, 1, |_| {});
        play(&mut m, 1, command::PLAY, 500.0 / 48_000.0);
        m.command(
            1,
            &AudioSourceCommand {
                kind: command::SET_SCHEDULED_END,
                time: 200.0 / 48_000.0,
                ..Default::default()
            },
        );
        // 2: empty clip (clip.frames == 0)
        source_with(&mut m, 2, 2, |_| {});
        play(&mut m, 2, command::PLAY, 0.0);
        // 3, 4, 5: non-finite pitch (NaN, +inf, -inf)
        for (h, pitch) in [(3, f32::NAN), (4, f32::INFINITY), (5, f32::NEG_INFINITY)] {
            source_with(&mut m, h, 1, |p| p.pitch = pitch);
            play(&mut m, h, command::PLAY, 0.0);
        }
        // 6: rejected multichannel input (6ch spatial in Prologic)
        source_with(&mut m, 6, 3, |p| p.spatial_blend = 0.5);
        play(&mut m, 6, command::PLAY, 0.0);
        m.update_suspension();
        m
    };

    let mut reference = build(false);
    let mut fast = build(true);
    reference.advance(1024);
    fast.advance_virtual(1024);
    for h in 1..=6 {
        let a = reference.source_state(h);
        let b = fast.source_state(h);
        assert_eq!(b.main, a.main, "source {h} main");
        assert_eq!(b.position.is_nan(), a.position.is_nan(), "source {h} nan");
        if !a.position.is_nan() {
            assert_eq!(b.position, a.position, "source {h} position");
        }
    }
    assert_eq!(
        fast.sources[&6].input_rejected,
        reference.sources[&6].input_rejected
    );
}

#[test]
fn backed_clip_lazy_hydration_and_unload_respects_active_voices() {
    let mut m = Mixer::new(MixerConfig::default());
    m.add_backed_clip(10, Clip::unloaded(2, 48_000, 1024), "guid-a".to_string());
    assert_eq!(
        m.clip_memory(),
        (1, 0),
        "unloaded clip must retain 0 PCM bytes"
    );
    assert_eq!(m.clip_backing_if_unloaded(10).as_deref(), Some("guid-a"));

    // Hydrate PCM on demand.
    let pcm: Vec<f32> = (0..2048).map(|i| (i as f32) * 0.0001).collect();
    assert!(m.set_clip_samples(10, pcm.clone()));
    assert_eq!(m.clip_memory(), (1, 2048 * std::mem::size_of::<f32>()));
    assert!(m.clip_backing_if_unloaded(10).is_none());

    // Subsequent set_clip_samples must not overwrite SetData edits.
    let mut edit = [0.75f32];
    assert!(m.clip_data(10, 0, &mut edit, true));
    assert!(m.set_clip_samples(10, vec![0.0; 2048]));
    let mut read = [0.0f32];
    assert!(m.clip_data(10, 0, &mut read, false));
    assert_eq!(read[0], 0.75);

    // Unload refuses while a voice is actively playing the clip.
    source_with(&mut m, 1, 10, |_| {});
    play(&mut m, 1, command::PLAY, 0.0);
    assert!(m.is_clip_in_use(10));
    assert!(!m.unload_clip_samples(10).0);
    assert_eq!(m.clip_memory(), (1, 2048 * std::mem::size_of::<f32>()));

    // After Stop, unload frees PCM memory back to 0 while keeping metadata & backing key.
    m.command(
        1,
        &AudioSourceCommand {
            kind: command::STOP,
            ..Default::default()
        },
    );
    assert!(!m.is_clip_in_use(10));
    assert!(m.unload_clip_samples(10).0);
    assert_eq!(m.clip_memory(), (1, 0));
    assert_eq!(m.clip_store.read().unwrap().clip(10).unwrap().frames, 1024);
    assert_eq!(m.clip_backing_if_unloaded(10).as_deref(), Some("guid-a"));

    // User-created (non-backed) clips never unload via unload_clip_samples.
    m.add_clip(11, Clip::new(1, 48_000, vec![0.25; 512]));
    assert!(!m.unload_clip_samples(11).0);
    assert_eq!(m.clip_memory(), (2, 512 * std::mem::size_of::<f32>()));

    // Unbacked AssetBundle clips added via add_clip_pcm stay resident across unload_clip_samples.
    let bundle_pcm = prepare_clip_pcm(vec![0.25; 256]);
    m.add_clip_pcm(12, Clip::unloaded(1, 48_000, 256), bundle_pcm);
    assert!(!m.unload_clip_samples(12).0);
    assert_eq!(
        m.clip_memory(),
        (
            3,
            512 * std::mem::size_of::<f32>() + 256 * std::mem::size_of::<i16>()
        )
    );

    // release_clip clears both clip and backing key.
    m.release_clip(10);
    assert!(m.clip_backing_if_unloaded(10).is_none());
}

#[test]
fn prepare_clip_pcm_handles_boundary_values_without_loss() {
    // Exact i16 boundaries: i16::MIN (-1.0), 0.0, i16::MAX (32767/32768).
    let exact = vec![
        (i16::MIN as f32) / 32768.0,
        0.0f32,
        (i16::MAX as f32) / 32768.0,
    ];
    match prepare_clip_pcm(exact.clone()) {
        PreparedClipPcm::I16(v) => assert_eq!(v, vec![i16::MIN, 0, i16::MAX]),
        _ => panic!("expected exact i16 compaction"),
    }
    // Values that do not round-trip bit-identically must stay F32.
    for non_exact in [
        -0.0f32,
        1.0f32,
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        0.3f32,
    ] {
        assert!(
            matches!(
                prepare_clip_pcm(vec![0.0, non_exact]),
                PreparedClipPcm::F32(_)
            ),
            "expected F32 fallback for {non_exact:?}"
        );
    }
    assert!(matches!(
        prepare_clip_pcm(Vec::new()),
        PreparedClipPcm::Empty
    ));
}

#[test]
fn lossless_pcm16_compaction_halves_ram_is_bit_exact_and_promotes_on_non_i16_write() {
    // Exact 16-bit PCM samples (e.g. from 16-bit WAV / PCM import).
    let exact_i16_floats: Vec<f32> = (-128i16..128).map(|q| (q as f32) / 32768.0).collect();
    let mut m = Mixer::new(MixerConfig::default());
    m.add_backed_clip(1, Clip::unloaded(1, 48_000, 256), "pcm16-asset".to_string());
    assert!(m.set_clip_samples(1, exact_i16_floats.clone()));
    // Stored as i16 (2 bytes/sample = 512 bytes instead of 1024 bytes).
    assert_eq!(m.clip_memory(), (1, 256 * std::mem::size_of::<i16>()));

    // Readback is bit-identical to original f32 values.
    let mut read = vec![0.0f32; 256];
    assert!(m.clip_data(1, 0, &mut read, false));
    for (a, b) in exact_i16_floats.iter().zip(read.iter()) {
        assert_eq!(a.to_bits(), b.to_bits());
    }

    // Playback output is bit-identical to an equivalent f32 clip.
    let mut ref_m = Mixer::new(MixerConfig::default());
    ref_m.add_clip(1, Clip::new(1, 48_000, exact_i16_floats.clone()));
    for mixer in [&mut m, &mut ref_m] {
        source_with(mixer, 10, 1, |_| {});
        play(mixer, 10, command::PLAY, 0.0);
    }
    let mut out_compact = vec![0.0f32; 256 * 2];
    let mut out_f32 = vec![0.0f32; 256 * 2];
    m.render(&mut out_compact, 2);
    ref_m.render(&mut out_f32, 2);
    for (a, b) in out_compact.iter().zip(out_f32.iter()) {
        assert_eq!(a.to_bits(), b.to_bits());
    }

    // Writing an exact i16 value keeps compact storage; writing a non-i16 float promotes to f32.
    let mut exact_write = [0.5f32];
    assert!(m.clip_data(1, 0, &mut exact_write, true));
    assert_eq!(m.clip_memory(), (1, 256 * std::mem::size_of::<i16>()));

    let mut non_i16 = [0.1234567f32];
    assert!(m.clip_data(1, 1, &mut non_i16, true));
    assert_eq!(m.clip_memory(), (1, 256 * std::mem::size_of::<f32>()));
    let mut verify = [0.0f32; 2];
    assert!(m.clip_data(1, 0, &mut verify, false));
    assert_eq!(verify[0], 0.5);
    assert_eq!(verify[1], 0.1234567);

    // Unloading frees both compact and promoted storage.
    m.command(
        10,
        &AudioSourceCommand {
            kind: command::STOP,
            ..Default::default()
        },
    );
    assert!(m.unload_clip_samples(1).0);
    assert_eq!(m.clip_memory(), (1, 0));
}

#[test]
fn hotpath_bench_64_spatial_sources_with_play_one_shot_bursts() {
    use std::time::Instant;

    let mut mixer = Mixer::new(MixerConfig::default());
    // 1s looping mono clip (48kHz) + 0.25s mono SFX clip (PCM16 compact & f32).
    let loop_samples: Vec<f32> = (0..48_000)
        .map(|i| ((i as f32) * 0.01).sin() * 0.1)
        .collect();
    let sfx_samples: Vec<f32> = (0..12_000)
        .map(|i| ((i as f32) * 0.04).sin() * 0.15)
        .collect();
    mixer.add_clip(1, Clip::new(1, 48_000, loop_samples));
    mixer.add_clip(2, Clip::new(1, 48_000, sfx_samples));

    const SOURCE_COUNT: u64 = 64;
    for s in 1..=SOURCE_COUNT {
        source_with(&mut mixer, s, 1, |p| {
            p.flags |= source_flags::LOOP;
            p.spatial_blend = 1.0;
            p.volume = 0.7;
            p.pitch = 1.0;
            p.position = Vector3 {
                x: (s as f32 - 32.0) * 0.5,
                y: 0.0,
                z: 3.0 + (s % 8) as f32,
            };
        });
        play(&mut mixer, s, command::PLAY, 0.0);
    }

    let mut output = vec![0.0f32; 256 * 2];

    let mut run_frame = |frame: usize| {
        let phase = (frame & 63) as f32 * 0.015;
        for s in 1..=SOURCE_COUNT {
            let mut params = SourceParams {
                clip: 1,
                flags: source_flags::LOOP,
                spatial_blend: 1.0,
                volume: 0.6 + 0.1 * (((frame + s as usize) & 3) as f32),
                pitch: 1.0,
                position: Vector3 {
                    x: (s as f32 - 32.0) * 0.5 + phase,
                    y: 0.0,
                    z: 3.0 + (s % 8) as f32,
                },
                ..Default::default()
            };
            // Every 4th source has non-unity pitch to exercise both unity and resampled paths.
            if (s & 3) == 0 {
                params.pitch = 1.05;
            }
            assert_eq!(mixer.update_source(s, params), 0);
        }
        let start = (frame * 8) % (SOURCE_COUNT as usize);
        for k in 0..8 {
            let handle = ((start + k) % (SOURCE_COUNT as usize) + 1) as u64;
            assert!(mixer.command(
                handle,
                &AudioSourceCommand {
                    kind: command::PLAY_ONE_SHOT,
                    clip: 2,
                    volume_scale: 0.75,
                    ..Default::default()
                },
            ));
        }
        // ~16.6ms frame at 48kHz ≈ 3 blocks of 256 frames (768 frames).
        for _ in 0..3 {
            mixer.render(&mut output, 2);
        }
    };

    for i in 0..20 {
        run_frame(i);
    }

    const SAMPLES: usize = 15;
    const FRAMES_PER_SAMPLE: usize = 16;
    let mut us_samples = [0.0f64; SAMPLES];
    for sample in &mut us_samples {
        let t0 = Instant::now();
        for f in 0..FRAMES_PER_SAMPLE {
            run_frame(100 + f);
        }
        let elapsed_us = t0.elapsed().as_secs_f64() * 1_000_000.0;
        *sample = elapsed_us / (FRAMES_PER_SAMPLE as f64);
    }
    us_samples.sort_by(|a, b| a.total_cmp(b));
    let median_us = us_samples[SAMPLES / 2];
    eprintln!(
        "[RUST BENCH - Audio Mixer 64 3D Sources + 8 OneShots/f + 3x256 Render] median: {median_us:.2} us/f"
    );
    assert!(output.iter().any(|&v| v.abs() > 1e-4));
    assert_eq!(mixer.playing_sources(), SOURCE_COUNT as usize);
}

#[test]
fn hotpath_bench_64_measured_spatial_sources_zero_rt_allocs() {
    use std::time::Instant;

    let mut mixer = Mixer::new(MixerConfig {
        sample_rate: 48_000,
        buffer_size: 1024,
        real_voices: 64,
        ..Default::default()
    });

    // Exercise mono f32, stereo f32, and mono exact-PCM16 clips on the measured 6000.0 path.
    let loop_mono: Vec<f32> = (0..48_000)
        .map(|i| ((i as f32) * 0.01).sin() * 0.1)
        .collect();
    let loop_stereo: Vec<f32> = (0..48_000 * 2)
        .map(|i| ((i as f32) * 0.013).sin() * 0.1)
        .collect();
    let sfx_pcm16: Vec<f32> = (0..12_000)
        .map(|i| (((i % 256) as i16 - 128) as f32 * 128.0) / 32768.0)
        .collect();
    mixer.add_clip(1, Clip::new(1, 48_000, loop_mono));
    mixer.add_clip(2, Clip::new(2, 48_000, loop_stereo));
    mixer.add_clip_pcm(
        3,
        Clip::unloaded(1, 48_000, 12_000),
        prepare_clip_pcm(sfx_pcm16),
    );

    const SOURCE_COUNT: u64 = 64;
    let base_flags =
        source_flags::LOOP | source_flags::SPATIAL_STEREO | source_flags::DECODED_RESAMPLING;
    for s in 1..=SOURCE_COUNT {
        let clip_id = if (s & 1) == 0 { 2 } else { 1 };
        source_with(&mut mixer, s, clip_id, |p| {
            p.flags = base_flags;
            p.spatial_blend = 1.0;
            p.volume = 0.7;
            p.pitch = if (s & 3) == 0 { 1.05 } else { 1.0 };
            p.position = Vector3 {
                x: (s as f32 - 32.0) * 0.5,
                y: 0.0,
                z: 3.0 + (s % 8) as f32,
            };
        });
        play(&mut mixer, s, command::PLAY, 0.0);
    }

    let mut output = vec![0.0f32; 256 * 2];
    let mut run_frame = |frame: usize| {
        let phase = (frame & 63) as f32 * 0.015;
        for s in 1..=SOURCE_COUNT {
            let clip_id = if (s & 1) == 0 { 2 } else { 1 };
            let params = SourceParams {
                clip: clip_id,
                flags: base_flags,
                spatial_blend: 1.0,
                volume: 0.6 + 0.1 * (((frame + s as usize) & 3) as f32),
                pitch: if (s & 3) == 0 { 1.05 } else { 1.0 },
                position: Vector3 {
                    x: (s as f32 - 32.0) * 0.5 + phase,
                    y: 0.0,
                    z: 3.0 + (s % 8) as f32,
                },
                ..Default::default()
            };
            assert_eq!(mixer.update_source(s, params), 0);
        }
        let start = (frame * 8) % (SOURCE_COUNT as usize);
        for k in 0..8 {
            let handle = ((start + k) % (SOURCE_COUNT as usize) + 1) as u64;
            assert!(mixer.command(
                handle,
                &AudioSourceCommand {
                    kind: command::PLAY_ONE_SHOT,
                    clip: 3,
                    volume_scale: 0.75,
                    ..Default::default()
                },
            ));
        }
        for _ in 0..3 {
            mixer.render(&mut output, 2);
        }
    };

    for i in 0..24 {
        run_frame(i);
    }

    const SAMPLES: usize = 15;
    const FRAMES_PER_SAMPLE: usize = 16;
    let mut us_samples = [0.0f64; SAMPLES];
    for sample in &mut us_samples {
        let t0 = Instant::now();
        for f in 0..FRAMES_PER_SAMPLE {
            run_frame(100 + f);
        }
        *sample = t0.elapsed().as_secs_f64() * 1_000_000.0 / (FRAMES_PER_SAMPLE as f64);
    }
    us_samples.sort_by(|a, b| a.total_cmp(b));
    let median_us = us_samples[SAMPLES / 2];
    eprintln!(
        "[RUST BENCH - Audio Mixer 64 Measured 3D Sources + 8 PCM16 OneShots/f + 3x256 Render] median: {median_us:.2} us/f"
    );

    // Verify steady-state render blocks perform zero heap allocations.
    crate::tests::allocations::start();
    for _ in 0..3 {
        mixer.render(&mut output, 2);
    }
    let render_allocs = crate::tests::allocations::finish();
    assert_eq!(render_allocs, 0);

    assert!(output.iter().all(|v| v.is_finite()));
    assert!(output.iter().any(|&v| v.abs() > 1e-4));
    assert_eq!(mixer.playing_sources(), SOURCE_COUNT as usize);
}

#[test]
fn fast_path_voice_rendering_and_direct_mix_match_general_path() {
    // Compare fast-path rendering (direct mix + specialized stereo/mono unity & resampled +
    // ramp prefix + steady tail, for both measured_matrix == true/false and f32/pcm16) against
    // an identical reference mixer forced off both fast paths (KEEP_OUTPUT disables direct mix;
    // scheduled start_at == 1 on frame 0 or a zero-gain extra/zone_send forces the general loop).
    let mono_f32: Vec<f32> = (0..4096)
        .map(|i| ((i as f32) * 0.071).sin() * 0.4)
        .collect();
    let stereo_f32: Vec<f32> = (0..4096 * 2)
        .map(|i| {
            let phase = (i / 2) as f32 * (if i % 2 == 0 { 0.053 } else { 0.089 });
            phase.sin() * 0.35
        })
        .collect();
    let mono_pcm16: Vec<f32> = (0..4096)
        .map(|i| (((i * 37) % 512) as i16 - 256) as f32 * 64.0 / 32768.0)
        .collect();
    let stereo_pcm16: Vec<f32> = (0..4096 * 2)
        .map(|i| (((i * 29) % 512) as i16 - 256) as f32 * 64.0 / 32768.0)
        .collect();

    for measured in [false, true] {
        for (clip_kind, channels, is_pcm16) in [
            (1u64, 1usize, false),
            (2u64, 2usize, false),
            (3u64, 1usize, true),
            (4u64, 2usize, true),
        ] {
            for pitch in [1.0f32, 1.13f32] {
                let mut fast = Mixer::new(MixerConfig::default());
                let mut slow = Mixer::new(MixerConfig::default());
                for m in [&mut fast, &mut slow] {
                    if is_pcm16 {
                        let samples = if channels == 1 {
                            mono_pcm16.clone()
                        } else {
                            stereo_pcm16.clone()
                        };
                        m.add_clip_pcm(
                            clip_kind,
                            Clip::unloaded(channels, 48_000, 4096),
                            prepare_clip_pcm(samples),
                        );
                    } else {
                        let samples = if channels == 1 {
                            mono_f32.clone()
                        } else {
                            stereo_f32.clone()
                        };
                        m.add_clip(clip_kind, Clip::new(channels, 48_000, samples));
                    }
                }
                // Force `slow` off both direct-mix (via KEEP_OUTPUT) and render_voice's stereo fast
                // path (via an active zero-mix reverb zone with ZONE_VOICE_SEND so `zone_send` is
                // Some while contributing exact 0.0 to output).
                let silent_zone = AudioFilterDescriptor {
                    reverb: [
                        -10000.0, -1000.0, -99.0, 1.49, 0.83, -2601.0, 0.007, 200.0, 0.011, 100.0,
                        100.0, 5000.0, 0.0, 250.0,
                    ],
                    ..component(1, filter_kind::REVERB, 0)
                };
                slow.update_zone(&silent_zone, true);

                let flags = source_flags::LOOP
                    | if measured {
                        source_flags::SPATIAL_STEREO | source_flags::DECODED_RESAMPLING
                    } else {
                        0
                    };
                let setup =
                    |m: &mut Mixer, extra_flags: u32, reverb_mix: f32, pos_x: f32, vol: f32| {
                        source_with(m, 1, clip_kind, |p| {
                            p.flags = flags | extra_flags;
                            p.spatial_blend = 1.0;
                            p.volume = vol;
                            p.pitch = pitch;
                            p.reverb_zone_mix = reverb_mix;
                            p.position = Vector3 {
                                x: pos_x,
                                y: 0.0,
                                z: 3.0,
                            };
                        });
                    };

                setup(&mut fast, 0, 0.0, -2.0, 0.8);
                setup(
                    &mut slow,
                    source_flags::KEEP_OUTPUT | source_flags::ZONE_VOICE_SEND,
                    0.0,
                    -2.0,
                    0.8,
                );
                play(&mut fast, 1, command::PLAY, 0.0);
                play(&mut slow, 1, command::PLAY, 0.0);

                // Block 0: startup fade prefix (64 frames) + steady tail (192 frames)
                // Block 1: steady gain (256 frames)
                // Block 2: moved 3D source -> gain ramp prefix/linear block ramp
                // Block 3: steady gain again + fresh overlapping PlayOneShot voice
                let mut out_fast = vec![0.0f32; 256 * 2];
                let mut out_slow = vec![0.0f32; 256 * 2];
                for block in 0..4 {
                    if block == 2 {
                        setup(&mut fast, 0, 0.0, 3.5, 0.55);
                        setup(
                            &mut slow,
                            source_flags::KEEP_OUTPUT | source_flags::ZONE_VOICE_SEND,
                            0.0,
                            3.5,
                            0.55,
                        );
                    }
                    if block == 3 {
                        for m in [&mut fast, &mut slow] {
                            assert!(m.command(
                                1,
                                &AudioSourceCommand {
                                    kind: command::PLAY_ONE_SHOT,
                                    clip: clip_kind,
                                    volume_scale: 0.6,
                                    ..Default::default()
                                },
                            ));
                        }
                    }
                    fast.render(&mut out_fast, 2);
                    slow.render(&mut out_slow, 2);
                    let max_diff = out_fast
                        .iter()
                        .zip(&out_slow)
                        .map(|(a, b)| (a - b).abs())
                        .fold(0.0f32, f32::max);
                    assert!(
                        max_diff <= 1e-6,
                        "fast vs slow mismatch (measured={measured}, clip={clip_kind}, pitch={pitch}, block={block}): max_diff={max_diff}"
                    );
                }
                assert!(out_fast.iter().any(|&v| v.abs() > 1e-4));
            }
        }
    }

    // Verify direct-mix bus routing matches buffered path for group_nodes and listener_bypass.
    let mut fast_bus = Mixer::new(MixerConfig::default());
    let mut slow_bus = Mixer::new(MixerConfig::default());
    for m in [&mut fast_bus, &mut slow_bus] {
        m.add_clip(1, Clip::new(1, 48_000, mono_f32.clone()));
        let mut group = filter_group(100, 0, "Attenuation");
        group.effects[0].gain = 0.5;
        group.effects[0].gain_immediate = true;
        m.configure_group(group).unwrap();
        // Listener low-pass filter so BYPASS_LISTENER_EFFECTS takes the listener_bypass bus.
        let lp = AudioFilterDescriptor {
            kind: filter_kind::LOWPASS,
            id: 1,
            cutoff: 500.0,
            resonance: 1.0,
            ..Default::default()
        };
        m.update_listener_filters(Ok(vec![lp]), true, false);
    }
    // Source 1 routed to group 100; Source 2 unrouted with BYPASS_LISTENER_EFFECTS.
    source_with(&mut fast_bus, 1, 1, |p| {
        p.group = 100;
        p.flags = source_flags::LOOP | source_flags::SPATIAL_STEREO;
    });
    source_with(&mut slow_bus, 1, 1, |p| {
        p.group = 100;
        p.flags = source_flags::LOOP | source_flags::SPATIAL_STEREO | source_flags::KEEP_OUTPUT;
    });
    source_with(&mut fast_bus, 2, 1, |p| {
        p.flags = source_flags::LOOP
            | source_flags::SPATIAL_STEREO
            | source_flags::BYPASS_LISTENER_EFFECTS;
    });
    source_with(&mut slow_bus, 2, 1, |p| {
        p.flags = source_flags::LOOP
            | source_flags::SPATIAL_STEREO
            | source_flags::BYPASS_LISTENER_EFFECTS
            | source_flags::KEEP_OUTPUT;
    });
    for m in [&mut fast_bus, &mut slow_bus] {
        play(m, 1, command::PLAY, 0.0);
        play(m, 2, command::PLAY, 0.0);
    }
    let mut out_fb = vec![0.0f32; 512 * 2];
    let mut out_sb = vec![0.0f32; 512 * 2];
    fast_bus.render(&mut out_fb, 2);
    slow_bus.render(&mut out_sb, 2);
    let bus_diff = out_fb
        .iter()
        .zip(&out_sb)
        .map(|(a, b)| (a - b).abs())
        .fold(0.0f32, f32::max);
    assert!(
        bus_diff <= 1e-6,
        "direct-mix bus routing mismatch: {bus_diff}"
    );
    assert!(out_fb.iter().any(|&v| v.abs() > 1e-4));
}

struct SyntheticCompressedDecoder {
    samples: Arc<[f32]>,
    channels: usize,
    cursor: usize,
}

impl CompressedDecoder for SyntheticCompressedDecoder {
    fn seek(&mut self, frame: usize) -> anyhow::Result<()> {
        let total_frames = self.samples.len() / self.channels.max(1);
        self.cursor = frame.min(total_frames);
        Ok(())
    }

    fn read_frames(&mut self, out: &mut [f32]) -> usize {
        let ch = self.channels.max(1);
        let total_frames = self.samples.len() / ch;
        let avail = total_frames.saturating_sub(self.cursor);
        let take = (out.len() / ch).min(avail);
        if take == 0 {
            return 0;
        }
        let start = self.cursor * ch;
        let count = take * ch;
        out[..count].copy_from_slice(&self.samples[start..start + count]);
        self.cursor += take;
        take
    }
}

struct SyntheticCompressedSource {
    samples: Arc<[f32]>,
    channels: usize,
    reported_resident_bytes: usize,
}

impl CompressedClipSource for SyntheticCompressedSource {
    fn resident_bytes(&self) -> usize {
        self.reported_resident_bytes
    }

    fn open_decoder(&self) -> anyhow::Result<Box<dyn CompressedDecoder>> {
        Ok(Box::new(SyntheticCompressedDecoder {
            samples: self.samples.clone(),
            channels: self.channels,
            cursor: 0,
        }))
    }
}

#[test]
fn prepare_clip_pcm_compact_halves_ram_for_normalized_assets_and_preserves_hdr_f32() {
    let frames = 48_000usize;
    let channels = 2usize;
    let mut normalized = Vec::with_capacity(frames * channels);
    for i in 0..frames {
        let t = i as f32 / 48_000.0;
        normalized.push((t * 440.0 * std::f32::consts::TAU).sin() * 0.85);
        normalized.push((t * 660.0 * std::f32::consts::TAU).cos() * 0.72);
    }
    let f32_bytes = normalized.len() * std::mem::size_of::<f32>();

    // Strict lossless API keeps F32 for non-exact floats.
    assert!(matches!(
        prepare_clip_pcm(normalized.clone()),
        PreparedClipPcm::F32(_)
    ));

    // Compact asset API quantizes normalized [-1.0, 1.0] floats to I16 (exact 2x RAM savings).
    let compact = prepare_clip_pcm_compact(normalized.clone());
    let i16_buf = match &compact {
        PreparedClipPcm::I16(buf) => buf,
        other => panic!(
            "expected compact I16, got {:?}",
            std::mem::discriminant(other)
        ),
    };
    assert_eq!(i16_buf.len() * std::mem::size_of::<i16>(), f32_bytes / 2);

    // Verify 16-bit SNR > 90 dB and max sample error <= 1/65536 + eps.
    let mut sig_pow = 0.0f64;
    let mut err_pow = 0.0f64;
    let mut max_err = 0.0f32;
    for (&orig, &q) in normalized.iter().zip(i16_buf.iter()) {
        let recon = f32::from(q) * (1.0 / 32768.0);
        let diff = (orig - recon).abs();
        max_err = max_err.max(diff);
        sig_pow += f64::from(orig) * f64::from(orig);
        err_pow += f64::from(diff) * f64::from(diff);
    }
    let snr_db = 10.0 * (sig_pow / err_pow.max(1e-30)).log10();
    assert!(
        max_err <= 2e-5 && snr_db > 90.0,
        "compact PCM16 fidelity out of bounds: max_err={max_err}, snr_db={snr_db:.2}"
    );

    // All exact i16 / 32768.0 values (including -1.0 and 32767/32768) round-trip bit-exact.
    let exact: Vec<f32> = (i16::MIN..=i16::MAX)
        .map(|s| f32::from(s) / 32768.0)
        .collect();
    match prepare_clip_pcm_compact(exact) {
        PreparedClipPcm::I16(q) => {
            for (i, &v) in q.iter().enumerate() {
                assert_eq!(v, i16::MIN.wrapping_add(i as i16));
            }
        }
        _ => panic!("expected exact I16 round-trip"),
    }

    // HDR (>1.0 / <-1.0) and non-finite (NaN / Inf) clips remain F32 without clamping.
    for hdr in [
        vec![0.0, 1.25, -0.5, 0.25],
        vec![0.0, -1.5, 0.5, 0.25],
        vec![0.0, f32::NAN, 0.5, 0.25],
        vec![0.0, f32::INFINITY, -0.5, 0.25],
    ] {
        assert!(matches!(
            prepare_clip_pcm_compact(hdr),
            PreparedClipPcm::F32(_)
        ));
    }

    // Mixer ClipStore reports exact halved byte count and SetData promotes I16 -> F32 cleanly.
    let mut mixer = Mixer::new(MixerConfig::default());
    mixer.add_clip_pcm(1, Clip::unloaded(channels, 48_000, frames), compact);
    assert_eq!(mixer.clip_memory(), (1, f32_bytes / 2));

    let hdr_write = [1.75f32, -1.25f32, 0.333_333_34, -0.666_666_7];
    assert!(mixer.clip_data(1, 10, &mut hdr_write.clone(), true));
    assert_eq!(mixer.clip_memory(), (1, f32_bytes));
    let mut read_back = [0.0f32; 4];
    assert!(mixer.clip_data(1, 10, &mut read_back, false));
    assert_eq!(read_back, hdr_write);
}

#[test]
fn compressed_and_streaming_clips_cut_ram_and_preserve_playback_parity() {
    let frames = 48_000usize;
    let channels = 2usize;
    let mut samples = Vec::with_capacity(frames * channels);
    for i in 0..frames {
        let t = i as f32 / 48_000.0;
        samples.push((t * 330.0 * std::f32::consts::TAU).sin() * 0.6);
        samples.push((t * 550.0 * std::f32::consts::TAU).cos() * 0.5);
    }
    let f32_bytes = samples.len() * std::mem::size_of::<f32>();
    let raw_bytes = 24_000usize; // 16x smaller than f32, 8x smaller than PCM16
    let shared: Arc<[f32]> = samples.clone().into();
    let comp_source: Arc<dyn CompressedClipSource> = Arc::new(SyntheticCompressedSource {
        samples: shared.clone(),
        channels,
        reported_resident_bytes: raw_bytes,
    });
    let stream_source: Arc<dyn CompressedClipSource> = Arc::new(SyntheticCompressedSource {
        samples: shared,
        channels,
        reported_resident_bytes: 0,
    });

    let mut m_comp = Mixer::new(MixerConfig::default());
    let mut m_ref = Mixer::new(MixerConfig::default());
    m_comp.output_rules.stream_completion = true;
    m_ref.output_rules.stream_completion = true;

    let mut comp_clip = Clip::unloaded(channels, 48_000, frames);
    comp_clip.disallows_negative_pitch = true;
    m_comp.add_backed_clip(1, comp_clip, "guid:comp".into());
    assert_eq!(m_comp.clip_memory(), (1, 0));
    let (installed, _) = m_comp.set_clip_compressed(1, comp_source.clone());
    assert!(installed);
    assert_eq!(m_comp.clip_memory(), (1, raw_bytes));
    assert!(raw_bytes * 16 <= f32_bytes);

    let mut stream_clip = Clip::unloaded(channels, 48_000, frames);
    stream_clip.disallows_negative_pitch = true;
    m_comp.add_clip_compressed(2, stream_clip, stream_source);
    assert_eq!(
        m_comp.clip_memory(),
        (2, raw_bytes),
        "Streaming clip must contribute 0 resident bytes"
    );

    let mut ref_clip = Clip::new(channels, 48_000, samples.clone());
    ref_clip.disallows_negative_pitch = true;
    m_ref.add_clip(1, ref_clip);

    // GetData works on compressed clips (including wraparound); SetData is rejected.
    let mut got = vec![0.0f32; 128 * channels];
    assert!(m_comp.clip_data(1, frames - 64, &mut got, false));
    for i in 0..128 {
        let idx = ((frames - 64 + i) % frames) * channels;
        assert!((got[i * 2] - samples[idx]).abs() < 1e-6);
        assert!((got[i * 2 + 1] - samples[idx + 1]).abs() < 1e-6);
    }
    assert!(!m_comp.clip_data(1, 0, &mut got, true));

    // 1. Steady-state playback, fractional pitch, SEEK, and concurrent PlayOneShot + 2nd source
    //    render identically to the full decoded reference.
    for m in [&mut m_comp, &mut m_ref] {
        source_with(m, 10, 1, |p| {
            p.volume = 0.8;
            p.pitch = 1.0;
        });
        source_with(m, 11, 1, |p| {
            p.volume = 0.4;
            p.pitch = 1.37;
        });
        play(m, 10, command::PLAY, 0.0);
        play(m, 11, command::PLAY, 0.0);
        assert!(m.command(
            10,
            &AudioSourceCommand {
                kind: command::PLAY_ONE_SHOT,
                clip: 1,
                volume_scale: 0.5,
                ..Default::default()
            },
        ));
    }

    // While playing, unload_clip_samples must refuse to unload the active clip.
    assert!(!m_comp.unload_clip_samples(1).0);

    let mut out_c = vec![0.0f32; 1024 * 2];
    let mut out_r = vec![0.0f32; 1024 * 2];
    for step in 0..4 {
        if step == 2 {
            for m in [&mut m_comp, &mut m_ref] {
                play(m, 10, command::SEEK, 20_000.0);
            }
        }
        m_comp.render(&mut out_c, 2);
        m_ref.render(&mut out_r, 2);
        let diff = out_c
            .iter()
            .zip(&out_r)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        assert!(
            diff < 1e-5,
            "compressed vs reference mismatch at step {step}: diff={diff}"
        );
    }
    assert!(out_c.iter().any(|&v| v.abs() > 0.1));

    // 2. Toggle LOOP mid-playback near EOF and verify seamless wraparound matches reference.
    for m in [&mut m_comp, &mut m_ref] {
        play(m, 11, command::STOP, 0.0);
        play(m, 10, command::SEEK, (frames - 256) as f64);
        source_with(m, 10, 1, |p| {
            p.volume = 1.0;
            p.pitch = 1.0;
            p.flags = source_flags::LOOP;
        });
    }
    m_comp.render(&mut out_c, 2);
    m_ref.render(&mut out_r, 2);
    let wrap_diff = out_c
        .iter()
        .zip(&out_r)
        .map(|(a, b)| (a - b).abs())
        .fold(0.0f32, f32::max);
    assert!(
        wrap_diff < 1e-5,
        "loop wraparound mismatch after mid-playback loop toggle: {wrap_diff}"
    );

    // 3. Negative pitch on compressed clip with `disallows_negative_pitch` clamps step to 0
    //    (matching Unity's Vorbis/ADPCM/MPEG rule) instead of crashing or reversing.
    for m in [&mut m_comp, &mut m_ref] {
        play(m, 10, command::STOP, 0.0);
        source_with(m, 10, 1, |p| {
            p.volume = 1.0;
            p.pitch = -1.0;
        });
        play(m, 10, command::PLAY, 0.0);
    }
    m_comp.render(&mut out_c, 2);
    m_ref.render(&mut out_r, 2);
    let neg_diff = out_c
        .iter()
        .zip(&out_r)
        .map(|(a, b)| (a - b).abs())
        .fold(0.0f32, f32::max);
    assert!(
        neg_diff < 1e-5,
        "negative pitch parity mismatch on compressed clip: {neg_diff}"
    );

    // 4. Stopping allows UnloadAudioData() to drop resident bytes to 0 and re-hydrating works.
    play(&mut m_comp, 10, command::STOP, 0.0);
    m_comp.render(&mut out_c, 2);
    let (unloaded, freed) = m_comp.unload_clip_samples(1);
    assert!(unloaded);
    assert!(freed.is_some());
    assert_eq!(m_comp.clip_memory(), (2, 0));
    let (reinstalled, _) = m_comp.set_clip_compressed(1, comp_source);
    assert!(reinstalled);
    assert_eq!(m_comp.clip_memory(), (2, raw_bytes));
}

#[test]
fn compressed_loop_toggle_off_after_wrap_finishes_current_loop_identically_to_reference() {
    let frames = 4096usize;
    let channels = 2usize;
    let mut samples = Vec::with_capacity(frames * channels);
    for i in 0..frames {
        let t = i as f32 / 48_000.0;
        samples.push((t * 440.0 * std::f32::consts::TAU).sin() * 0.65);
        samples.push((t * 660.0 * std::f32::consts::TAU).cos() * 0.55);
    }
    let source: Arc<dyn CompressedClipSource> = Arc::new(SyntheticCompressedSource {
        samples: samples.clone().into(),
        channels,
        reported_resident_bytes: 2_048,
    });

    let mut m_comp = Mixer::new(MixerConfig::default());
    let mut m_ref = Mixer::new(MixerConfig::default());
    m_comp.output_rules.stream_completion = true;
    m_ref.output_rules.stream_completion = true;

    m_comp.add_clip_compressed(1, Clip::unloaded(channels, 48_000, frames), source);
    m_ref.add_clip(1, Clip::new(channels, 48_000, samples));

    for m in [&mut m_comp, &mut m_ref] {
        source_with(m, 10, 1, |p| {
            p.volume = 1.0;
            p.pitch = 1.0;
            p.flags = source_flags::LOOP;
        });
        play(m, 10, command::PLAY, 0.0);
    }

    let mut out_c = vec![0.0f32; 1024 * 2];
    let mut out_r = vec![0.0f32; 1024 * 2];
    // Render 5 blocks (5120 frames = 1.25 loops) so the voice has wrapped past `frames`.
    for step in 0..5 {
        m_comp.render(&mut out_c, 2);
        m_ref.render(&mut out_r, 2);
        let diff = out_c
            .iter()
            .zip(&out_r)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        assert!(
            diff < 1e-5,
            "pre-toggle wrap mismatch at block {step}: diff={diff}"
        );
    }
    assert_eq!(m_comp.source_state(10).main, voice_state::PLAYING);
    assert_eq!(m_ref.source_state(10).main, voice_state::PLAYING);

    // Disable LOOP after wrapping: voice must finish the current loop iteration (frames 5120..8192)
    // instead of cutting off immediately.
    for m in [&mut m_comp, &mut m_ref] {
        source_with(m, 10, 1, |p| {
            p.volume = 1.0;
            p.pitch = 1.0;
            p.flags = 0;
        });
    }

    let mut post_toggle_peak = 0.0f32;
    for step in 0..5 {
        m_comp.render(&mut out_c, 2);
        m_ref.render(&mut out_r, 2);
        let diff = out_c
            .iter()
            .zip(&out_r)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        assert!(
            diff < 1e-5,
            "post-toggle mismatch at block {step}: diff={diff}"
        );
        if step < 3 {
            for &s in &out_c {
                post_toggle_peak = post_toggle_peak.max(s.abs());
            }
            assert_eq!(
                m_comp.source_state(10).main,
                m_ref.source_state(10).main,
                "voice state diverged at post-toggle block {step}"
            );
        }
    }
    assert!(
        post_toggle_peak > 0.2,
        "voice must continue playing through end of current loop (peak={post_toggle_peak})"
    );
    assert_eq!(m_comp.source_state(10).main, voice_state::NONE);
    assert_eq!(m_ref.source_state(10).main, voice_state::NONE);
    assert_eq!(
        m_comp.source_state(10).position,
        m_ref.source_state(10).position
    );
}

#[test]
fn compressed_multichannel_6ch_playback_and_getdata_match_reference() {
    let frames = 4096usize;
    let channels = 6usize;
    let mut samples = Vec::with_capacity(frames * channels);
    for i in 0..frames {
        let t = i as f32 / 48_000.0;
        for ch in 0..channels {
            let freq = 220.0 + ch as f32 * 110.0;
            let amp = 0.25 + ch as f32 * 0.08;
            samples.push((t * freq * std::f32::consts::TAU).sin() * amp);
        }
    }
    let source: Arc<dyn CompressedClipSource> = Arc::new(SyntheticCompressedSource {
        samples: samples.clone().into(),
        channels,
        reported_resident_bytes: 4_096,
    });

    let mut m_comp = Mixer::new(MixerConfig::default());
    let mut m_ref = Mixer::new(MixerConfig::default());
    m_comp.add_clip_compressed(1, Clip::unloaded(channels, 48_000, frames), source);
    m_ref.add_clip(1, Clip::new(channels, 48_000, samples.clone()));

    // Empty GetData returns true without failing on compressed clips.
    assert!(m_comp.clip_data(1, 0, &mut [], false));

    // Multi-channel GetData wrapping past EOF matches exact interleaved 6-channel samples.
    let mut got = vec![0.0f32; 256 * channels];
    assert!(m_comp.clip_data(1, frames - 100, &mut got, false));
    for f in 0..256 {
        let src_frame = (frames - 100 + f) % frames;
        for ch in 0..channels {
            assert!(
                (got[f * channels + ch] - samples[src_frame * channels + ch]).abs() < 1e-6,
                "6ch GetData mismatch at frame {f} ch {ch}"
            );
        }
    }

    for m in [&mut m_comp, &mut m_ref] {
        source_with(m, 12, 1, |p| {
            p.volume = 0.9;
            p.pitch = 1.15;
            p.flags = source_flags::LOOP;
        });
        play(m, 12, command::PLAY, 0.0);
    }

    let mut out_c = vec![0.0f32; 1024 * 2];
    let mut out_r = vec![0.0f32; 1024 * 2];
    for step in 0..4 {
        m_comp.render(&mut out_c, 2);
        m_ref.render(&mut out_r, 2);
        let diff = out_c
            .iter()
            .zip(&out_r)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        assert!(
            diff < 1e-5,
            "6ch compressed render mismatch at step {step}: diff={diff}"
        );
    }
    assert!(out_c.iter().any(|&v| v.abs() > 0.05));
}

#[test]
fn streamed_and_compressed_fast_path_matches_decoded_reference_across_modes() {
    for channels in [1usize, 2usize] {
        let frames = 12_288usize;
        let mut samples = Vec::with_capacity(frames * channels);
        for i in 0..frames {
            let t = i as f32 / 48_000.0;
            samples.push((t * 310.0 * std::f32::consts::TAU).sin() * 0.55);
            if channels == 2 {
                samples.push((t * 530.0 * std::f32::consts::TAU).cos() * 0.45);
            }
        }
        let shared: Arc<[f32]> = samples.clone().into();
        let comp_source: Arc<dyn CompressedClipSource> = Arc::new(SyntheticCompressedSource {
            samples: shared.clone(),
            channels,
            reported_resident_bytes: 2048,
        });

        for measured in [false, true] {
            for pitch in [1.0f32, 0.73f32, 1.61f32] {
                let mut m_comp = Mixer::new(MixerConfig::default());
                let mut m_stream = Mixer::new(MixerConfig::default());
                let mut m_ref = Mixer::new(MixerConfig::default());

                m_comp.add_clip_compressed(
                    1,
                    Clip::unloaded(channels, 48_000, frames),
                    comp_source.clone(),
                );
                let cursor = Arc::new(std::sync::atomic::AtomicUsize::new(0));
                let provider_samples = shared.clone();
                let provider_cursor = cursor.clone();
                let mut stream_clip = Clip::unloaded(channels, 48_000, frames);
                stream_clip.stream = true;
                stream_clip.provider = Some(StreamProvider(Arc::new(move |dst: &mut [f32]| {
                    let total_samples = frames * channels;
                    let mut pos = provider_cursor.load(std::sync::atomic::Ordering::Relaxed);
                    for sample in dst.iter_mut() {
                        *sample = provider_samples[pos % total_samples];
                        pos = (pos + 1) % total_samples;
                    }
                    provider_cursor.store(pos, std::sync::atomic::Ordering::Relaxed);
                })));
                m_stream.add_clip(1, stream_clip);
                m_ref.add_clip(1, Clip::new(channels, 48_000, samples.clone()));

                let flags = source_flags::LOOP
                    | if measured {
                        source_flags::SPATIAL_STEREO
                    } else {
                        0
                    };
                for m in [&mut m_comp, &mut m_stream, &mut m_ref] {
                    source_with(m, 1, 1, |p| {
                        p.volume = 0.85;
                        p.pitch = pitch;
                        p.pan_stereo = -0.35;
                        p.spatial_blend = 0.5;
                        p.position = Vector3 {
                            x: 4.0,
                            y: 0.0,
                            z: 2.0,
                        };
                        p.flags = flags;
                    });
                    play(m, 1, command::PLAY, 0.0);
                }

                let mut out_c = vec![0.0f32; 1024 * 2];
                let mut out_s = vec![0.0f32; 1024 * 2];
                let mut out_r = vec![0.0f32; 1024 * 2];
                for block in 0..8 {
                    if block == 3 {
                        // Mid-playback spatial & pan ramp exercises the ramping fast path too.
                        for m in [&mut m_comp, &mut m_stream, &mut m_ref] {
                            source_with(m, 1, 1, |p| {
                                p.volume = 0.45;
                                p.pitch = pitch;
                                p.pan_stereo = 0.6;
                                p.spatial_blend = 0.8;
                                p.position = Vector3 {
                                    x: -3.0,
                                    y: 1.0,
                                    z: 5.0,
                                };
                                p.flags = flags;
                            });
                        }
                    }
                    m_comp.render(&mut out_c, 2);
                    m_stream.render(&mut out_s, 2);
                    m_ref.render(&mut out_r, 2);
                    let diff_cs = out_c
                        .iter()
                        .zip(&out_s)
                        .map(|(a, b)| (a - b).abs())
                        .fold(0.0f32, f32::max);
                    assert!(
                        diff_cs < 1e-6,
                        "compressed vs provider stream mismatch ch={channels} measured={measured} pitch={pitch} block={block}: diff={diff_cs}"
                    );
                    let diff_cr = out_c
                        .iter()
                        .zip(&out_r)
                        .map(|(a, b)| (a - b).abs())
                        .fold(0.0f32, f32::max);
                    assert!(
                        diff_cr < 1e-4,
                        "compressed vs decoded ref mismatch ch={channels} measured={measured} pitch={pitch} block={block}: diff={diff_cr}"
                    );
                }
                assert!(out_c.iter().any(|&v| v.abs() > 0.01));
            }
        }
    }
}

#[test]
fn degenerate_and_nan_clips_do_not_panic_and_render_cleanly() {
    let mut m = Mixer::new(MixerConfig::default());
    // Zero-frame clip.
    m.add_clip(1, Clip::new(2, 48_000, Vec::new()));
    // Unloaded clip shell (0 resident samples, non-zero metadata frames).
    m.add_backed_clip(2, Clip::unloaded(1, 48_000, 1024), "guid:unloaded".into());
    // Clip containing NaN samples.
    m.add_clip(3, Clip::new(1, 48_000, vec![0.1, f32::NAN, -0.2, 0.3]));

    source_with(&mut m, 1, 1, |p| p.volume = 1.0);
    source_with(&mut m, 2, 2, |p| p.volume = 1.0);
    source_with(&mut m, 3, 3, |p| {
        p.volume = 1.0;
        p.pitch = f32::NAN;
    });
    for h in [1, 2, 3] {
        play(&mut m, h, command::PLAY, 0.0);
    }
    let mut out = vec![0.0f32; 512 * 2];
    m.render(&mut out, 2);
    // Zero-frame clip terminates cleanly on first render.
    assert_eq!(m.source_state(1).main, voice_state::NONE);
    // Stopping and unloading backed clip frees cleanly with zero resident bytes.
    play(&mut m, 2, command::STOP, 0.0);
    m.render(&mut out, 2);
    assert!(m.unload_clip_samples(2).0);
}

#[test]
fn output_ring_wraparound_and_oversized_push_preserve_exact_samples() {
    let mut ring = Ring::new();
    let mut reference = vec![0.0f32; RING_FRAMES * 2];
    let mut ref_write = 0usize;

    let mut next_val = 1usize;
    // Exercise small, odd, block-sized, wraparound, and >RING_FRAMES pushes.
    for chunk_frames in [1usize, 7, 256, 1024, 9000, 7500, RING_FRAMES + 313, 19] {
        let mut stereo = Vec::with_capacity(chunk_frames * 2);
        for _ in 0..chunk_frames {
            stereo.push(next_val as f32 * 0.0001);
            stereo.push(-(next_val as f32) * 0.0001);
            next_val += 1;
        }
        ring.push(&stereo);
        for frame in stereo.chunks_exact(2) {
            reference[ref_write * 2] = frame[0];
            reference[ref_write * 2 + 1] = frame[1];
            ref_write = (ref_write + 1) % RING_FRAMES;
        }
        for req_len in [1usize, 64, 4096, RING_FRAMES, RING_FRAMES + 16] {
            for ch in [0usize, 1usize] {
                let mut got = vec![-1.0f32; req_len];
                let mut expected = vec![0.0f32; req_len];
                ring.latest(ch, &mut got);
                let n = req_len.min(RING_FRAMES);
                let skip = req_len - n;
                for (i, dst) in expected[skip..].iter_mut().enumerate() {
                    let frame = (ref_write + RING_FRAMES - n + i) % RING_FRAMES;
                    *dst = reference[frame * 2 + ch];
                }
                assert_eq!(
                    got.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
                    expected.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
                    "Ring mismatch after chunk={chunk_frames}, req={req_len}, ch={ch}"
                );
            }
        }
    }
}
